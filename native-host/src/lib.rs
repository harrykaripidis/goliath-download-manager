//! Goliath native messaging host.
//!
//! Bridges the Chrome/Firefox native messaging protocol (length-prefixed JSON
//! on stdin/stdout) to the Goliath Download Manager app's loopback HTTP bridge
//! (`bridge.json` + `POST /v1/bridge`). Launches the app if the bridge is not
//! reachable and waits (bounded) for it to come up.
//!
//! The crate is split so that every piece can be unit tested without spawning
//! real processes:
//!
//! - [`frame`]: native messaging framing and the stdin/stdout loop.
//! - [`http`]: tiny blocking HTTP/1.1 client over `std::net::TcpStream`.
//! - [`bridge`]: data-dir resolution, `bridge.json` parsing, health + forward.
//! - [`host`]: dispatch + app launch + bounded wait/retry orchestration.

#![forbid(unsafe_code)]

pub mod bridge;
pub mod frame;
pub mod host;
pub mod http;

#[cfg(test)]
pub(crate) mod test_support;
