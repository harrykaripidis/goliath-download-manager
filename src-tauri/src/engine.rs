//! Segmented (dynamic work-stealing) and single-stream download engine.

use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use reqwest::Client;
use tokio_util::sync::CancellationToken;

use crate::filename::parse_content_range;
use crate::models::SegmentInfo;
use crate::probe::{
    apply_headers, error_code_for_stream_status, http_status_message, RequestHeaders,
    STREAM_STALL_TIMEOUT,
};
use crate::ratelimit::RateLimiter;

const MAX_SEGMENTS: usize = 128;
const MIN_SEGMENTS_CAP: usize = 64;
const READ_RETRIES: usize = 3;

/// A failure that ends a download run with a stable error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    pub code: String,
    pub message: String,
}

impl RunFailure {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        RunFailure {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Final outcome of an engine run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineOutcome {
    Completed,
    Cancelled,
    Failed(RunFailure),
}

// ---------------------------------------------------------------------------
// Segment state
// ---------------------------------------------------------------------------

pub struct LiveSegment {
    pub index: usize,
    pub start: u64,
    /// Exclusive end offset (shrinks when the segment is split).
    pub end: AtomicU64,
    /// Next byte offset to request/reserve.
    pub cursor: AtomicU64,
    /// Bytes successfully written for this segment.
    pub written: AtomicU64,
    pub done: AtomicBool,
    pub active: AtomicBool,
    pub write_lock: Mutex<()>,
}

impl LiveSegment {
    fn blank(index: usize, start: u64, end: u64, active: bool) -> Self {
        let end = end.max(start);
        LiveSegment {
            index,
            start,
            end: AtomicU64::new(end),
            cursor: AtomicU64::new(start),
            written: AtomicU64::new(0),
            done: AtomicBool::new(start >= end),
            active: AtomicBool::new(active && start < end),
            write_lock: Mutex::new(()),
        }
    }

    fn from_saved(index: usize, info: &SegmentInfo) -> Self {
        let end = info.end.max(info.start);
        let downloaded = info.downloaded.min(end - info.start);
        let complete = info.done || info.start + downloaded >= end;
        let cursor = if complete { end } else { info.start + downloaded };
        LiveSegment {
            index,
            start: info.start,
            end: AtomicU64::new(end),
            cursor: AtomicU64::new(cursor),
            written: AtomicU64::new(if complete { end - info.start } else { downloaded }),
            done: AtomicBool::new(complete),
            active: AtomicBool::new(false),
            write_lock: Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> SegmentInfo {
        let end = self.end.load(Ordering::Acquire);
        let cursor = self.cursor.load(Ordering::Acquire);
        let done = self.done.load(Ordering::Acquire) || cursor >= end;
        let written = self.written.load(Ordering::Acquire).min(end.saturating_sub(self.start));
        SegmentInfo {
            index: self.index,
            start: self.start,
            end,
            downloaded: written,
            done,
            active: self.active.load(Ordering::Acquire) && !done,
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Upper bound on the number of segments for a given total size.
pub fn segment_cap(total_size: u64, min_segment_bytes: u64) -> usize {
    let min = min_segment_bytes.max(1);
    let ratio = total_size / min;
    ratio.max(MIN_SEGMENTS_CAP as u64).min(MAX_SEGMENTS as u64) as usize
}

/// Initial contiguous, approximately equal half-open ranges for a fresh range download.
pub fn plan_initial_segments(
    total_size: u64,
    connections: usize,
    min_segment_bytes: u64,
) -> Vec<(u64, u64)> {
    if total_size == 0 {
        return vec![(0, 0)];
    }
    let min = min_segment_bytes.max(1);
    let want = total_size / min;
    let connections = connections.max(1) as u64;
    let n = want.clamp(1, connections) as usize;
    let base = total_size / n as u64;
    let remainder = total_size % n as u64;
    let mut ranges = Vec::with_capacity(n);
    let mut start = 0u64;
    for i in 0..n {
        let len = base + if (i as u64) < remainder { 1 } else { 0 };
        ranges.push((start, start + len));
        start += len;
    }
    ranges
}

/// Shared live state of one running download.
pub struct LiveState {
    pub segments: Mutex<Vec<Arc<LiveSegment>>>,
    pub written: AtomicU64,
    pub total_size: AtomicU64,
    pub max_segments: usize,
    pub min_segment_bytes: u64,
    pub per_download: Arc<RateLimiter>,
}

impl LiveState {
    pub fn new_range(
        total_size: u64,
        plan: &[(u64, u64)],
        min_segment_bytes: u64,
        per_download: Arc<RateLimiter>,
    ) -> Arc<Self> {
        let segments = plan
            .iter()
            .enumerate()
            .map(|(i, (s, e))| Arc::new(LiveSegment::blank(i, *s, *e, false)))
            .collect();
        Arc::new(LiveState {
            segments: Mutex::new(segments),
            written: AtomicU64::new(0),
            total_size: AtomicU64::new(total_size),
            max_segments: segment_cap(total_size, min_segment_bytes),
            min_segment_bytes: min_segment_bytes.max(1),
            per_download,
        })
    }

    pub fn from_saved_range(
        total_size: u64,
        saved: &[SegmentInfo],
        min_segment_bytes: u64,
        per_download: Arc<RateLimiter>,
    ) -> Arc<Self> {
        let mut segments: Vec<Arc<LiveSegment>> = saved
            .iter()
            .enumerate()
            .map(|(i, info)| Arc::new(LiveSegment::from_saved(i, info)))
            .collect();
        // Repair indices so they are always sequential.
        for (i, seg) in segments.iter_mut().enumerate() {
            if seg.index != i {
                let end = seg.end.load(Ordering::Acquire);
                let cur = seg.cursor.load(Ordering::Acquire);
                let written = seg.written.load(Ordering::Acquire);
                let done = seg.done.load(Ordering::Acquire);
                let active = seg.active.load(Ordering::Acquire);
                *seg = Arc::new(LiveSegment {
                    index: i,
                    start: seg.start,
                    end: AtomicU64::new(end),
                    cursor: AtomicU64::new(cur),
                    written: AtomicU64::new(written),
                    done: AtomicBool::new(done),
                    active: AtomicBool::new(active),
                    write_lock: Mutex::new(()),
                });
            }
        }
        let written: u64 = segments
            .iter()
            .map(|s| s.written.load(Ordering::Acquire))
            .sum();
        let min = min_segment_bytes.max(1);
        let cap = segment_cap(total_size, min).max(segments.len());
        Arc::new(LiveState {
            segments: Mutex::new(segments),
            written: AtomicU64::new(written),
            total_size: AtomicU64::new(total_size),
            max_segments: cap,
            min_segment_bytes: min,
            per_download,
        })
    }

    pub fn new_single(total_size: u64, per_download: Arc<RateLimiter>) -> Arc<Self> {
        let seg = Arc::new(LiveSegment::blank(0, 0, total_size, true));
        Arc::new(LiveState {
            segments: Mutex::new(vec![seg]),
            written: AtomicU64::new(0),
            total_size: AtomicU64::new(total_size),
            max_segments: 1,
            min_segment_bytes: u64::MAX / 4,
            per_download,
        })
    }

    /// Snapshot segments ordered by byte offset, with sequential `index`
    /// values matching their display order. (Dynamic splits append segments to
    /// the internal list; sorting keeps the UI's progress bar continuous.)
    pub fn snapshot(&self) -> Vec<SegmentInfo> {
        let segs = lock_unpoisoned(&self.segments);
        let mut items: Vec<SegmentInfo> = segs.iter().map(|s| s.snapshot()).collect();
        items.sort_by_key(|s| (s.start, s.end));
        for (i, item) in items.iter_mut().enumerate() {
            item.index = i;
        }
        items
    }

    pub fn total_written(&self) -> u64 {
        self.written.load(Ordering::Acquire)
    }

    pub fn total_size(&self) -> u64 {
        self.total_size.load(Ordering::Acquire)
    }

    pub fn all_done(&self) -> bool {
        let segs = lock_unpoisoned(&self.segments);
        !segs.is_empty()
            && segs.iter().all(|s| {
                s.done.load(Ordering::Acquire)
                    || s.cursor.load(Ordering::Acquire) >= s.end.load(Ordering::Acquire)
            })
    }

    /// Claim an inactive, unfinished segment (e.g. restored from a paused run).
    pub fn claim_saved(&self) -> Option<Arc<LiveSegment>> {
        let segs = lock_unpoisoned(&self.segments);
        for seg in segs.iter() {
            if seg.done.load(Ordering::Acquire) || seg.active.load(Ordering::Acquire) {
                continue;
            }
            if seg.cursor.load(Ordering::Acquire) >= seg.end.load(Ordering::Acquire) {
                continue;
            }
            if !seg.active.swap(true, Ordering::AcqRel) {
                return Some(seg.clone());
            }
        }
        None
    }

    /// Split the active segment with the largest remaining bytes, provided it
    /// still has at least `2 * min_segment_bytes` left and the cap is not reached.
    /// The new half is returned already claimed (active) by the caller.
    pub fn split_largest(&self) -> Option<Arc<LiveSegment>> {
        let mut segs = lock_unpoisoned(&self.segments);
        if segs.len() >= self.max_segments {
            return None;
        }
        let threshold = self.min_segment_bytes.saturating_mul(2);
        let mut best: Option<(usize, u64)> = None;
        for (i, seg) in segs.iter().enumerate() {
            if seg.done.load(Ordering::Acquire) || !seg.active.load(Ordering::Acquire) {
                continue;
            }
            let remaining = seg
                .end
                .load(Ordering::Acquire)
                .saturating_sub(seg.cursor.load(Ordering::Acquire));
            if remaining >= threshold && best.map_or(true, |(_, b)| remaining > b) {
                best = Some((i, remaining));
            }
        }
        let (victim_idx, _) = best?;
        let victim = segs[victim_idx].clone();
        let _guard = lock_unpoisoned(&victim.write_lock);
        // Re-check under the write lock: the worker may have advanced or finished.
        if victim.done.load(Ordering::Acquire) || !victim.active.load(Ordering::Acquire) {
            return None;
        }
        let cursor = victim.cursor.load(Ordering::Acquire);
        let old_end = victim.end.load(Ordering::Acquire);
        let remaining = old_end.saturating_sub(cursor);
        if remaining < threshold {
            return None;
        }
        let mid = cursor + remaining / 2;
        victim.end.store(mid, Ordering::Release);
        let index = segs.len();
        let new_seg = Arc::new(LiveSegment::blank(index, mid, old_end, true));
        segs.push(new_seg.clone());
        Some(new_seg)
    }
}

fn finish_segment(seg: &LiveSegment) {
    let _guard = lock_unpoisoned(&seg.write_lock);
    let end = seg.end.load(Ordering::Acquire);
    if seg.cursor.load(Ordering::Acquire) >= end {
        seg.done.store(true, Ordering::Release);
        seg.active.store(false, Ordering::Release);
    }
}

fn release_active(seg: &LiveSegment) {
    seg.active.store(false, Ordering::Release);
}

/// Mark every segment complete (used after finalization).
pub fn mark_all_segments_done(live: &LiveState) {
    let segs = lock_unpoisoned(&live.segments);
    for seg in segs.iter() {
        let _guard = lock_unpoisoned(&seg.write_lock);
        let end = seg.end.load(Ordering::Acquire);
        seg.cursor.store(end, Ordering::Release);
        seg.written.store(end.saturating_sub(seg.start), Ordering::Release);
        seg.done.store(true, Ordering::Release);
        seg.active.store(false, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// Positioned file writes
// ---------------------------------------------------------------------------

/// Write the whole buffer at an absolute offset (loops over partial writes).
#[cfg(windows)]
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.seek_write(&buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write the whole buffer",
            ));
        }
        done += n;
    }
    Ok(())
}

#[cfg(unix)]
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.write_at(&buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write the whole buffer",
            ));
        }
        done += n;
    }
    Ok(())
}

#[cfg(not(any(windows, unix)))]
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut clone = file.try_clone()?;
    clone.seek(SeekFrom::Start(offset))?;
    clone.write_all(buf)
}

async fn write_chunk(file: Arc<File>, data: Bytes, offset: u64) -> io::Result<()> {
    tokio::task::spawn_blocking(move || write_all_at(&file, &data, offset))
        .await
        .map_err(|e| io::Error::other(format!("write task failed: {e}")))?
}

/// Coalesce network chunks into larger positioned writes. One 256 KiB write per
/// worker instead of one tiny blocking task per socket read keeps CPU and thread
/// pool churn low on fast connections (and with 32 workers).
const WRITE_BATCH_BYTES: usize = 256 * 1024;
/// Flush a partially filled batch after this much quiet time so slow connections
/// still show responsive progress and cancellation/checkpoints stay fresh.
const WRITE_BATCH_LINGER: Duration = Duration::from_millis(80);

// ---------------------------------------------------------------------------
// Range (segmented) download
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct RangeWorkerCtx {
    pub client: Client,
    pub url: String,
    pub headers: RequestHeaders,
    pub file: Arc<File>,
    pub live: Arc<LiveState>,
    pub global: Arc<RateLimiter>,
}

enum FetchErr {
    Cancelled,
    Retryable { code: &'static str, message: String },
    Fatal(RunFailure),
}

enum SegErr {
    Cancelled,
    Fatal(RunFailure),
}

enum StreamEnd {
    Complete,
    SegmentFull,
}

fn classify_reqwest(e: reqwest::Error, during: &str) -> (&'static str, String) {
    let timed_out = e.is_timeout();
    let detail = e.without_url();
    if timed_out {
        ("timeout", format!("Timed out while {during}: {detail}"))
    } else {
        ("network", format!("Network error while {during}: {detail}"))
    }
}

async fn fetch_range_into_segment(
    ctx: &RangeWorkerCtx,
    seg: &Arc<LiveSegment>,
    cancel: &CancellationToken,
) -> Result<StreamEnd, FetchErr> {
    let (cur, end) = (
        seg.cursor.load(Ordering::Acquire),
        seg.end.load(Ordering::Acquire),
    );
    if cur >= end {
        return Ok(StreamEnd::SegmentFull);
    }
    let req = ctx
        .client
        .get(&ctx.url)
        .header(RANGE, format!("bytes={}-{}", cur, end - 1))
        .header(ACCEPT_ENCODING, "identity");
    let req = apply_headers(req, &ctx.headers);
    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(FetchErr::Cancelled),
        r = req.send() => r.map_err(|e| {
            let (code, message) = classify_reqwest(e, "requesting data");
            FetchErr::Retryable { code, message }
        })?,
    };

    let status = resp.status();
    if status.as_u16() != 206 {
        if status.is_success() {
            return Err(FetchErr::Fatal(RunFailure::new(
                "server_changed",
                "The server ignored the range request and sent the whole file",
            )));
        }
        return Err(FetchErr::Fatal(RunFailure::new(
            error_code_for_stream_status(status.as_u16()),
            http_status_message(status.as_u16()),
        )));
    }
    if let Some(cr) = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range)
    {
        if let Some(start) = cr.start {
            if start != cur {
                return Err(FetchErr::Fatal(RunFailure::new(
                    "server_changed",
                    "The server returned an unexpected byte range",
                )));
            }
        }
    }

    let mut stream = resp.bytes_stream();
    let mut pending: Vec<u8> = Vec::with_capacity(WRITE_BATCH_BYTES);
    let mut batch_started: Option<Instant> = None;
    loop {
        let wait = if pending.is_empty() { STREAM_STALL_TIMEOUT } else { WRITE_BATCH_LINGER };
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(FetchErr::Cancelled),
            r = tokio::time::timeout(wait, stream.next()) => r,
        };
        let chunk = match next {
            Err(_elapsed) => {
                if !pending.is_empty() {
                    // Quiet connection: flush what we have, then keep waiting with
                    // the full stall timeout on the next iteration.
                    batch_started = None;
                    if flush_range_batch(ctx, seg, &mut pending).await? {
                        finish_segment(seg);
                        return Ok(StreamEnd::SegmentFull);
                    }
                    continue;
                }
                return Err(FetchErr::Retryable {
                    code: "timeout",
                    message: "The connection stalled while downloading".to_string(),
                });
            }
            Ok(None) => break,
            Ok(Some(Err(e))) => {
                let (code, message) = classify_reqwest(e, "reading data");
                // Preserve any valid bytes received before the connection broke.
                if !pending.is_empty() {
                    if flush_range_batch(ctx, seg, &mut pending).await? {
                        finish_segment(seg);
                        return Ok(StreamEnd::SegmentFull);
                    }
                }
                return Err(FetchErr::Retryable { code, message });
            }
            Ok(Some(Ok(bytes))) => bytes,
        };
        if chunk.is_empty() {
            continue;
        }

        // Rate limiting: global bucket, then the per-download bucket.
        if !ctx.global.acquire(chunk.len() as u64, cancel).await {
            return Err(FetchErr::Cancelled);
        }
        if !ctx.live.per_download.acquire(chunk.len() as u64, cancel).await {
            return Err(FetchErr::Cancelled);
        }

        if pending.is_empty() {
            batch_started = Some(Instant::now());
        }
        pending.extend_from_slice(&chunk);
        let batch_full = pending.len() >= WRITE_BATCH_BYTES;
        let batch_old = batch_started
            .map(|t| t.elapsed() >= WRITE_BATCH_LINGER)
            .unwrap_or(false);
        if batch_full || batch_old {
            batch_started = None;
            if flush_range_batch(ctx, seg, &mut pending).await? {
                finish_segment(seg);
                return Ok(StreamEnd::SegmentFull);
            }
        }
    }

    // End of stream: flush anything still buffered.
    if flush_range_batch(ctx, seg, &mut pending).await? {
        finish_segment(seg);
        return Ok(StreamEnd::SegmentFull);
    }
    let (cur_now, end_now) = (
        seg.cursor.load(Ordering::Acquire),
        seg.end.load(Ordering::Acquire),
    );
    if cur_now >= end_now {
        Ok(StreamEnd::Complete)
    } else {
        Err(FetchErr::Retryable {
            code: "network",
            message: "The connection closed before the segment finished".to_string(),
        })
    }
}

/// Write buffered bytes for a range segment with one positioned write.
/// Reserves only the portion that still fits inside the (possibly shrunken)
/// segment range, so concurrent splits never overlap. Returns `true` when the
/// segment is finished (full or swallowed by a split).
async fn flush_range_batch(
    ctx: &RangeWorkerCtx,
    seg: &Arc<LiveSegment>,
    pending: &mut Vec<u8>,
) -> Result<bool, FetchErr> {
    if pending.is_empty() {
        return Ok(seg.cursor.load(Ordering::Acquire) >= seg.end.load(Ordering::Acquire));
    }
    let batch_len = pending.len() as u64;
    let (allowed, offset) = {
        let _guard = lock_unpoisoned(&seg.write_lock);
        let end_now = seg.end.load(Ordering::Acquire);
        let cur_now = seg.cursor.load(Ordering::Acquire);
        if cur_now >= end_now {
            pending.clear();
            return Ok(true);
        }
        let allowed = batch_len.min(end_now - cur_now);
        seg.cursor.store(cur_now + allowed, Ordering::Release);
        (allowed, cur_now)
    };
    let data = Bytes::copy_from_slice(&pending[..allowed as usize]);
    pending.clear();
    match write_chunk(ctx.file.clone(), data, offset).await {
        Ok(()) => {
            seg.written.fetch_add(allowed, Ordering::AcqRel);
            ctx.live.written.fetch_add(allowed, Ordering::AcqRel);
            let cur_now = seg.cursor.load(Ordering::Acquire);
            let end_now = seg.end.load(Ordering::Acquire);
            Ok(allowed < batch_len || cur_now >= end_now)
        }
        Err(e) => {
            // Roll the reservation back; the download fails with `disk`.
            {
                let _guard = lock_unpoisoned(&seg.write_lock);
                if seg.cursor.load(Ordering::Acquire) == offset + allowed {
                    seg.cursor.store(offset, Ordering::Release);
                }
            }
            Err(FetchErr::Fatal(RunFailure::new(
                "disk",
                format!("Failed to write data to disk: {e}"),
            )))
        }
    }
}

async fn process_segment(
    ctx: &RangeWorkerCtx,
    seg: &Arc<LiveSegment>,
    cancel: &CancellationToken,
) -> Result<(), SegErr> {
    let mut attempt: usize = 0;
    loop {
        if cancel.is_cancelled() {
            release_active(seg);
            return Err(SegErr::Cancelled);
        }
        let cur = seg.cursor.load(Ordering::Acquire);
        let end = seg.end.load(Ordering::Acquire);
        if cur >= end {
            finish_segment(seg);
            return Ok(());
        }
        match fetch_range_into_segment(ctx, seg, cancel).await {
            Ok(StreamEnd::Complete) | Ok(StreamEnd::SegmentFull) => {
                finish_segment(seg);
                return Ok(());
            }
            Err(FetchErr::Cancelled) => {
                release_active(seg);
                return Err(SegErr::Cancelled);
            }
            Err(FetchErr::Fatal(f)) => {
                release_active(seg);
                return Err(SegErr::Fatal(f));
            }
            Err(FetchErr::Retryable { code, message }) => {
                attempt += 1;
                if attempt > READ_RETRIES {
                    release_active(seg);
                    return Err(SegErr::Fatal(RunFailure::new(code, message)));
                }
                let delay = match attempt {
                    1 => 500,
                    2 => 1000,
                    _ => 2000,
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        release_active(seg);
                        return Err(SegErr::Cancelled);
                    }
                    _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                }
            }
        }
    }
}

async fn range_worker(
    ctx: RangeWorkerCtx,
    cancel: CancellationToken,
    first_error: Arc<Mutex<Option<RunFailure>>>,
) {
    loop {
        if cancel.is_cancelled() || lock_unpoisoned(&first_error).is_some() {
            return;
        }
        let Some(seg) = ctx.live.claim_saved().or_else(|| ctx.live.split_largest()) else {
            return;
        };
        match process_segment(&ctx, &seg, &cancel).await {
            Ok(()) => continue,
            Err(SegErr::Cancelled) => return,
            Err(SegErr::Fatal(failure)) => {
                {
                    let mut slot = lock_unpoisoned(&first_error);
                    if slot.is_none() {
                        *slot = Some(failure);
                    }
                }
                cancel.cancel();
                return;
            }
        }
    }
}

/// Run the segmented download with `workers` concurrent workers until all bytes
/// are written, the user cancels, or a fatal error occurs.
pub async fn run_range_download(
    ctx: RangeWorkerCtx,
    workers: usize,
    cancel: CancellationToken,
) -> EngineOutcome {
    let op_cancel = cancel.child_token();
    let first_error: Arc<Mutex<Option<RunFailure>>> = Arc::new(Mutex::new(None));
    let live = ctx.live.clone();
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..workers.max(1) {
        let worker_ctx = ctx.clone();
        let worker_cancel = op_cancel.clone();
        let worker_error = first_error.clone();
        set.spawn(async move {
            range_worker(worker_ctx, worker_cancel, worker_error).await;
        });
    }
    while let Some(joined) = set.join_next().await {
        if let Err(join_err) = joined {
            let mut slot = lock_unpoisoned(&first_error);
            if slot.is_none() {
                *slot = Some(RunFailure::new(
                    "unknown",
                    format!("A download worker stopped unexpectedly: {join_err}"),
                ));
            }
            op_cancel.cancel();
        }
    }
    if let Some(failure) = lock_unpoisoned(&first_error).take() {
        return EngineOutcome::Failed(failure);
    }
    if cancel.is_cancelled() {
        return EngineOutcome::Cancelled;
    }
    if live.all_done() && live.total_written() == live.total_size() {
        EngineOutcome::Completed
    } else {
        EngineOutcome::Failed(RunFailure::new(
            "network",
            "The download ended before all data was received",
        ))
    }
}

// ---------------------------------------------------------------------------
// Single-stream download
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct SingleStreamCtx {
    pub client: Client,
    pub url: String,
    pub headers: RequestHeaders,
    pub file: Arc<File>,
    pub live: Arc<LiveState>,
    pub global: Arc<RateLimiter>,
}

fn reset_single_stream(file: &File, live: &LiveState, known_total: u64) -> io::Result<()> {
    file.set_len(0)?;
    live.written.store(0, Ordering::Release);
    live.total_size.store(known_total, Ordering::Release);
    let segs = lock_unpoisoned(&live.segments);
    if let Some(seg) = segs.first() {
        let _guard = lock_unpoisoned(&seg.write_lock);
        seg.end.store(known_total, Ordering::Release);
        seg.cursor.store(0, Ordering::Release);
        seg.written.store(0, Ordering::Release);
        seg.done.store(false, Ordering::Release);
        seg.active.store(true, Ordering::Release);
    }
    Ok(())
}

fn finish_single_stream(live: &LiveState, total: u64) {
    live.total_size.store(total, Ordering::Release);
    let segs = lock_unpoisoned(&live.segments);
    if let Some(seg) = segs.first() {
        let _guard = lock_unpoisoned(&seg.write_lock);
        seg.end.store(total, Ordering::Release);
        seg.cursor.store(total, Ordering::Release);
        seg.written.store(total, Ordering::Release);
        seg.done.store(true, Ordering::Release);
        seg.active.store(false, Ordering::Release);
    }
}

/// Run a non-resumable single-stream download. Always restarts from zero on retry.
pub async fn run_single_stream(ctx: SingleStreamCtx, cancel: CancellationToken) -> EngineOutcome {
    let mut attempt: usize = 0;
    // Content-Length learned from the probe (may be 0 when unknown).
    let mut known_total = ctx.live.total_size();
    loop {
        if cancel.is_cancelled() {
            return EngineOutcome::Cancelled;
        }
        if let Err(e) = reset_single_stream(&ctx.file, &ctx.live, known_total) {
            return EngineOutcome::Failed(RunFailure::new(
                "disk",
                format!("Failed to prepare the partial file: {e}"),
            ));
        }
        match single_stream_attempt(&ctx, &cancel, &mut known_total).await {
            Ok(()) => return EngineOutcome::Completed,
            Err(SingleErr::Cancelled) => return EngineOutcome::Cancelled,
            Err(SingleErr::Fatal(f)) => return EngineOutcome::Failed(f),
            Err(SingleErr::Retryable { code, message }) => {
                attempt += 1;
                if attempt > READ_RETRIES {
                    return EngineOutcome::Failed(RunFailure::new(code, message));
                }
                let delay = match attempt {
                    1 => 500,
                    2 => 1000,
                    _ => 2000,
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return EngineOutcome::Cancelled,
                    _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                }
            }
        }
    }
}

enum SingleErr {
    Cancelled,
    Retryable { code: &'static str, message: String },
    Fatal(RunFailure),
}

fn parse_content_length_header(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
}

async fn single_stream_attempt(
    ctx: &SingleStreamCtx,
    cancel: &CancellationToken,
    known_total: &mut u64,
) -> Result<(), SingleErr> {
    let req = ctx
        .client
        .get(&ctx.url)
        .header(ACCEPT_ENCODING, "identity");
    let req = apply_headers(req, &ctx.headers);
    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(SingleErr::Cancelled),
        r = req.send() => r.map_err(|e| {
            let (code, message) = classify_reqwest(e, "connecting");
            SingleErr::Retryable { code, message }
        })?,
    };
    let status = resp.status();
    if !status.is_success() {
        return Err(SingleErr::Fatal(RunFailure::new(
            error_code_for_stream_status(status.as_u16()),
            http_status_message(status.as_u16()),
        )));
    }
    if let Some(len) = parse_content_length_header(&resp) {
        *known_total = len;
        ctx.live.total_size.store(len, Ordering::Release);
        let segs = lock_unpoisoned(&ctx.live.segments);
        if let Some(seg) = segs.first() {
            seg.end.store(len, Ordering::Release);
        }
    }
    if *known_total == 0 {
        // Empty body with explicit Content-Length: 0. Still consume the stream
        // to detect an unexpected body.
        let segs = lock_unpoisoned(&ctx.live.segments);
        if let Some(seg) = segs.first() {
            seg.end.store(0, Ordering::Release);
        }
    }

    let mut stream = resp.bytes_stream();
    let mut pending: Vec<u8> = Vec::with_capacity(WRITE_BATCH_BYTES);
    let mut batch_started: Option<Instant> = None;
    loop {
        let wait = if pending.is_empty() { STREAM_STALL_TIMEOUT } else { WRITE_BATCH_LINGER };
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(SingleErr::Cancelled),
            r = tokio::time::timeout(wait, stream.next()) => r,
        };
        let chunk = match next {
            Err(_elapsed) => {
                if !pending.is_empty() {
                    batch_started = None;
                    flush_single_batch(ctx, *known_total, &mut pending).await?;
                    continue;
                }
                return Err(SingleErr::Retryable {
                    code: "timeout",
                    message: "The connection stalled while downloading".to_string(),
                });
            }
            Ok(None) => break,
            Ok(Some(Err(e))) => {
                let (code, message) = classify_reqwest(e, "reading data");
                if !pending.is_empty() {
                    flush_single_batch(ctx, *known_total, &mut pending).await?;
                }
                return Err(SingleErr::Retryable { code, message });
            }
            Ok(Some(Ok(bytes))) => bytes,
        };
        if chunk.is_empty() {
            continue;
        }
        if !ctx.global.acquire(chunk.len() as u64, cancel).await {
            return Err(SingleErr::Cancelled);
        }
        if !ctx.live.per_download.acquire(chunk.len() as u64, cancel).await {
            return Err(SingleErr::Cancelled);
        }
        if pending.is_empty() {
            batch_started = Some(Instant::now());
        }
        pending.extend_from_slice(&chunk);
        let batch_full = pending.len() >= WRITE_BATCH_BYTES;
        let batch_old = batch_started
            .map(|t| t.elapsed() >= WRITE_BATCH_LINGER)
            .unwrap_or(false);
        if batch_full || batch_old {
            batch_started = None;
            flush_single_batch(ctx, *known_total, &mut pending).await?;
        }
    }

    flush_single_batch(ctx, *known_total, &mut pending).await?;

    let written = ctx.live.total_written();
    if *known_total > 0 && written < *known_total {
        return Err(SingleErr::Retryable {
            code: "network",
            message: "The connection closed before the download finished".to_string(),
        });
    }
    let total = (*known_total).max(written);
    finish_single_stream(&ctx.live, total);
    Ok(())
}

/// Write buffered bytes for the single-stream segment with one positioned write.
async fn flush_single_batch(
    ctx: &SingleStreamCtx,
    known_total: u64,
    pending: &mut Vec<u8>,
) -> Result<(), SingleErr> {
    if pending.is_empty() {
        return Ok(());
    }
    let batch_len = pending.len() as u64;
    let seg = {
        let segs = lock_unpoisoned(&ctx.live.segments);
        match segs.first() {
            Some(seg) => seg.clone(),
            None => {
                return Err(SingleErr::Fatal(RunFailure::new(
                    "unknown",
                    "Missing segment state",
                )))
            }
        }
    };
    let offset = {
        let _guard = lock_unpoisoned(&seg.write_lock);
        let cur = seg.cursor.load(Ordering::Acquire);
        seg.cursor.store(cur + batch_len, Ordering::Release);
        cur
    };
    let data = Bytes::copy_from_slice(pending);
    pending.clear();
    match write_chunk(ctx.file.clone(), data, offset).await {
        Ok(()) => {
            let _guard = lock_unpoisoned(&seg.write_lock);
            seg.written.fetch_add(batch_len, Ordering::AcqRel);
            let written_now = seg.written.load(Ordering::Acquire);
            if known_total > 0 {
                seg.end.store(known_total.max(written_now), Ordering::Release);
            } else {
                seg.end.store(written_now, Ordering::Release);
            }
            ctx.live.written.fetch_add(batch_len, Ordering::AcqRel);
            Ok(())
        }
        Err(e) => {
            {
                let _guard = lock_unpoisoned(&seg.write_lock);
                if seg.cursor.load(Ordering::Acquire) == offset + batch_len {
                    seg.cursor.store(offset, Ordering::Release);
                }
            }
            Err(SingleErr::Fatal(RunFailure::new(
                "disk",
                format!("Failed to write data to disk: {e}"),
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_splits_into_contiguous_equal_ranges() {
        let plan = plan_initial_segments(1000, 4, 100);
        assert_eq!(plan.len(), 4);
        assert_eq!(plan[0].0, 0);
        assert_eq!(plan.last().unwrap().1, 1000);
        for w in plan.windows(2) {
            assert_eq!(w[0].1, w[1].0);
            assert!(w[0].1 - w[0].0 >= 100);
        }
        let total: u64 = plan.iter().map(|(s, e)| e - s).sum();
        assert_eq!(total, 1000);
    }

    #[test]
    fn plan_clamps_segment_count_to_connections_and_minimum_one() {
        // 10 MiB with 1 MiB minimum and 8 connections → 8 segments.
        let plan = plan_initial_segments(10 * 1024 * 1024, 8, 1024 * 1024);
        assert_eq!(plan.len(), 8);
        // 4 MiB with 1 MiB minimum and 8 connections → 4 segments.
        let plan = plan_initial_segments(4 * 1024 * 1024, 8, 1024 * 1024);
        assert_eq!(plan.len(), 4);
        // Tiny file → 1 segment.
        let plan = plan_initial_segments(1000, 8, 1024 * 1024);
        assert_eq!(plan, vec![(0, 1000)]);
        // 32 connections never exceed 32.
        let plan = plan_initial_segments(1000 * 1024 * 1024, 32, 1024 * 1024);
        assert_eq!(plan.len(), 32);
    }

    #[test]
    fn plan_handles_indivisible_sizes() {
        let plan = plan_initial_segments(10, 3, 1);
        assert_eq!(plan.len(), 3);
        assert_eq!(plan[0], (0, 4));
        assert_eq!(plan[1], (4, 7));
        assert_eq!(plan[2], (7, 10));
    }

    #[test]
    fn segment_cap_bounds() {
        assert_eq!(segment_cap(1, 1024 * 1024), 64);
        assert_eq!(segment_cap(100 * 1024 * 1024, 1024 * 1024), 100);
        assert_eq!(segment_cap(1000 * 1024 * 1024, 1024 * 1024), 128);
    }

    #[test]
    fn claims_saved_segments_before_splitting() {
        let per = Arc::new(RateLimiter::new(0));
        let live = LiveState::new_range(1000, &[(0, 500), (500, 1000)], 100, per);
        let a = live.claim_saved().unwrap();
        assert_eq!(a.start, 0);
        let b = live.claim_saved().unwrap();
        assert_eq!(b.start, 500);
        assert!(live.claim_saved().is_none());
        // Splitting 500 bytes with min 100 (needs >= 200 remaining) works.
        let c = live.split_largest().unwrap();
        assert_eq!(live.segments.lock().unwrap().len(), 3);
        assert!(c.active.load(Ordering::Acquire));
        assert!(c.end.load(Ordering::Acquire) - c.start >= 250);
    }

    #[test]
    fn split_shrinks_victim_and_respects_threshold() {
        let per = Arc::new(RateLimiter::new(0));
        // 1000 bytes with a 256-byte minimum → threshold 512, one active segment.
        let live = LiveState::new_range(1000, &[(0, 1000)], 256, per);
        let a = live.claim_saved().unwrap();
        let new_seg = live.split_largest().unwrap();
        assert_eq!(a.end.load(Ordering::Acquire), 500);
        assert_eq!(new_seg.start, 500);
        assert_eq!(new_seg.end.load(Ordering::Acquire), 1000);
        assert!(new_seg.active.load(Ordering::Acquire));
        assert_eq!(new_seg.cursor.load(Ordering::Acquire), 500);
        // Both halves have 500 bytes remaining (< 2 * 256) → no further split.
        assert!(live.split_largest().is_none());
        let snap = live.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].end, 500);
        assert_eq!(snap[1].start, 500);
        assert_eq!(snap[1].end, 1000);
    }

    #[test]
    fn split_picks_largest_remaining_segment() {
        let per = Arc::new(RateLimiter::new(0));
        let live = LiveState::new_range(1000, &[(0, 500), (500, 1000)], 100, per);
        let a = live.claim_saved().unwrap();
        let b = live.claim_saved().unwrap();
        // Advance `a` near its end: remaining 100; `b` still has 500.
        a.cursor.store(400, Ordering::Release);
        let new_seg = live.split_largest().unwrap();
        // Victim must be `b` (largest remaining): [500,1000) → [500,750) + [750,1000).
        assert_eq!(a.end.load(Ordering::Acquire), 500);
        assert_eq!(b.end.load(Ordering::Acquire), 750);
        assert_eq!(new_seg.start, 750);
        assert_eq!(new_seg.end.load(Ordering::Acquire), 1000);
    }

    #[test]
    fn cap_limits_splits() {
        let per = Arc::new(RateLimiter::new(0));
        // 16 MiB total, min 256 KiB → cap = 64; initial 1 segment (plan forces a single range).
        let live = LiveState::new_range(16 * 1024 * 1024, &[(0, 16 * 1024 * 1024)], 256 * 1024, per);
        assert_eq!(live.max_segments, 64);
        let _first = live.claim_saved().unwrap();
        // Simulate repeated splits without workers advancing: split_largest picks
        // the newly created active segment (same remaining as the other half).
        for _ in 0..63 {
            assert!(live.split_largest().is_some());
        }
        assert_eq!(live.segments.lock().unwrap().len(), 64);
        assert!(live.split_largest().is_none());
    }

    #[test]
    fn saved_segments_restore_cursor_and_written() {
        let per = Arc::new(RateLimiter::new(0));
        let saved = vec![
            SegmentInfo { index: 0, start: 0, end: 100, downloaded: 100, done: true, active: false },
            SegmentInfo { index: 1, start: 100, end: 300, downloaded: 50, done: false, active: true },
        ];
        let live = LiveState::from_saved_range(300, &saved, 10, per);
        assert_eq!(live.total_written(), 150);
        let snap = live.snapshot();
        assert_eq!(snap[0].done, true);
        assert_eq!(snap[0].downloaded, 100);
        assert_eq!(snap[1].downloaded, 50);
        assert_eq!(snap[1].active, false, "saved segments are inactive after restore");
        // Only the incomplete segment is claimable.
        let claimed = live.claim_saved().unwrap();
        assert_eq!(claimed.start, 100);
        assert_eq!(claimed.cursor.load(Ordering::Acquire), 150);
        assert!(live.claim_saved().is_none());
    }

    #[test]
    fn snapshot_reflects_split_progress() {
        let per = Arc::new(RateLimiter::new(0));
        let live = LiveState::new_range(1000, &[(0, 1000)], 100, per);
        let seg = live.claim_saved().unwrap();
        seg.cursor.store(200, Ordering::Release);
        seg.written.store(200, Ordering::Release);
        live.written.store(200, Ordering::Release);
        let new_seg = live.split_largest().unwrap();
        let snap = live.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].end, 600);
        assert_eq!(snap[0].downloaded, 200);
        assert!(!snap[0].done);
        assert_eq!(snap[1].start, 600);
        assert_eq!(snap[1].end, 1000);
        assert_eq!(snap[1].downloaded, 0);
        assert!(snap[1].active);
        assert_eq!(seg.index, 0);
        assert_eq!(new_seg.index, 1);
    }

    #[test]
    fn write_all_at_writes_at_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pos.bin");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        file.set_len(10).unwrap();
        write_all_at(&file, b"hello", 0).unwrap();
        write_all_at(&file, b"world", 5).unwrap();
        write_all_at(&file, b"!!", 8).unwrap();
        drop(file);
        let content = std::fs::read(&path).unwrap();
        assert_eq!(&content, b"hellowor!!");
    }

    #[test]
    fn mark_all_segments_done_completes_state() {
        let per = Arc::new(RateLimiter::new(0));
        let live = LiveState::new_range(300, &[(0, 150), (150, 300)], 10, per);
        let _ = live.claim_saved();
        mark_all_segments_done(&live);
        assert!(live.all_done());
        let snap = live.snapshot();
        assert!(snap.iter().all(|s| s.done && !s.active && s.downloaded == s.end - s.start));
    }
}
