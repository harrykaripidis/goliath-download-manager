import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { __resetMockForTests, mockBackend } from "./mock";
import type { PendingConfirmation, Settings } from "./types";

beforeEach(() => {
  __resetMockForTests();
});

afterEach(() => {
  __resetMockForTests();
});

describe("mock download confirmation flow", () => {
  it("simulates a browser download, emits confirm://requested and lists it as pending", async () => {
    const seen: PendingConfirmation[] = [];
    const off = await mockBackend.onConfirmRequested((pending) => seen.push(pending));
    const pending = await mockBackend.simulateBrowserDownload();
    expect(seen).toHaveLength(1);
    expect(seen[0].id).toBe(pending.id);
    expect(pending.url).toMatch(/^https:\/\//);
    expect(pending.createdAt).toBeGreaterThan(0);
    const list = await mockBackend.listPendingConfirmations();
    expect(list.map((p) => p.id)).toContain(pending.id);
    off();
  });

  it("prepares probe-style details with defaults, category folder and free space", async () => {
    const pending = await mockBackend.simulateBrowserDownload();
    const details = await mockBackend.prepareDownloadConfirmation(pending.id);
    expect(details.id).toBe(pending.id);
    expect(details.filename).toBe("goliath-product-demo-4k.mp4");
    expect(details.category).toBe("videos");
    expect(details.size).toBe(1_284_000_000);
    expect(details.resumable).toBe(true);
    expect(details.host).toBe("cdn.example.com");
    expect(details.saveDir).toBe("C:\\Users\\demo\\Downloads\\Videos");
    // ~158 GiB simulated free space
    expect(details.freeSpaceBytes).toBeGreaterThan(150 * 1024 ** 3);
    expect(details.source).toBe("browser");
  });

  it("confirms with note, own folder and remembered folder, creating a paused item", async () => {
    const pending = await mockBackend.simulateBrowserDownload();
    await mockBackend.prepareDownloadConfirmation(pending.id);
    const settingsEvents: Settings[] = [];
    const off = await mockBackend.onSettingsUpdated((s) => settingsEvents.push(s));

    const item = await mockBackend.confirmPendingDownload({
      id: pending.id,
      category: "documents",
      saveDir: "D:\\Media",
      ownFolder: true,
      rememberFolder: true,
      note: "  Keep for the weekend  ",
      start: false,
    });

    expect(item.status).toBe("paused");
    expect(item.note).toBe("Keep for the weekend");
    expect(item.category).toBe("documents");
    expect(item.categoryLocked).toBe(true);
    expect(item.source).toBe("browser");
    expect(item.totalSize).toBe(1_284_000_000);
    expect(item.speedLimitKbps).toBe(0);
    // Own folder: <saveDir>\<filename stem>\<filename>
    expect(item.savePath).toBe("D:\\Media\\goliath-product-demo-4k\\goliath-product-demo-4k.mp4");
    expect(item.tempPath).toBe(`${item.savePath}.goliath.part`);

    expect(await mockBackend.listPendingConfirmations()).toHaveLength(0);
    const updated = await mockBackend.getSettings();
    expect(updated.rememberedFolders.documents).toBe("D:\\Media");
    expect(settingsEvents.at(-1)?.rememberedFolders.documents).toBe("D:\\Media");

    const dir = await mockBackend.getCategorySaveDir("documents");
    expect(dir.saveDir).toBe("D:\\Media");
    expect(dir.freeSpaceBytes).toBeGreaterThan(0);

    off();
  });

  it("starts confirmed downloads in the queue and keeps notes null when omitted", async () => {
    const pending = await mockBackend.simulateBrowserDownload();
    const item = await mockBackend.confirmPendingDownload({
      id: pending.id,
      category: "videos",
      saveDir: "C:\\Users\\demo\\Downloads\\Videos",
      ownFolder: false,
      rememberFolder: false,
      note: "   ",
      start: true,
    });
    expect(["queued", "downloading"]).toContain(item.status);
    expect(item.note).toBeNull();
    expect(item.savePath).toBe("C:\\Users\\demo\\Downloads\\Videos\\goliath-product-demo-4k.mp4");
    // The created item is listed by listDownloads.
    const all = await mockBackend.listDownloads();
    expect(all.some((d) => d.id === item.id)).toBe(true);
  });

  it("resolves unknown-size pending items and missing filenames during preparation", async () => {
    // 3rd pool entry has filename null, 6th has size null.
    await mockBackend.simulateBrowserDownload();
    await mockBackend.simulateBrowserDownload();
    const third = await mockBackend.simulateBrowserDownload();
    expect(third.filename).toBeNull();
    const thirdDetails = await mockBackend.prepareDownloadConfirmation(third.id);
    expect(thirdDetails.filename).toBe("photo-studio-pro-2026-win64.exe");
    expect(thirdDetails.size).toBe(312_000_000);

    await mockBackend.simulateBrowserDownload();
    await mockBackend.simulateBrowserDownload();
    const sixth = await mockBackend.simulateBrowserDownload();
    expect(sixth.size).toBeNull();
    const sixthDetails = await mockBackend.prepareDownloadConfirmation(sixth.id);
    expect(sixthDetails.size).toBeGreaterThan(0);
  });

  it("cancels pending confirmations and rejects unknown ids", async () => {
    const pending = await mockBackend.simulateBrowserDownload();
    await mockBackend.cancelPendingDownload(pending.id);
    expect((await mockBackend.listPendingConfirmations()).some((p) => p.id === pending.id)).toBe(false);
    await expect(mockBackend.prepareDownloadConfirmation(pending.id)).rejects.toThrow(/not_found/);
    await expect(
      mockBackend.confirmPendingDownload({
        id: pending.id,
        category: "other",
        saveDir: "C:\\Temp",
        ownFolder: false,
        rememberFolder: false,
        note: null,
        start: true,
      }),
    ).rejects.toThrow(/not_found/);
  });

  it("reports free space per folder deterministically", async () => {
    const a1 = await mockBackend.getFreeSpace("C:\\Users\\demo\\Downloads");
    const a2 = await mockBackend.getFreeSpace("C:\\Users\\demo\\Downloads");
    const b = await mockBackend.getFreeSpace("D:\\Media");
    expect(a1).toBe(a2);
    expect(a1).toBeGreaterThan(150 * 1024 ** 3);
    expect(b).toBeGreaterThan(150 * 1024 ** 3);
    expect(a1).not.toBe(b);
  });

  it("adds rememberedFolders to settings patches and keeps defaults empty", async () => {
    const initial = await mockBackend.getSettings();
    expect(initial.rememberedFolders).toEqual({});
    const updated = await mockBackend.updateSettings({
      rememberedFolders: { audio: "E:\\Music" },
    });
    expect(updated.rememberedFolders).toEqual({ audio: "E:\\Music" });
    const dir = await mockBackend.getCategorySaveDir("audio");
    expect(dir.saveDir).toBe("E:\\Music");
    // Other categories still use the default download folder layout.
    const videoDir = await mockBackend.getCategorySaveDir("videos");
    expect(videoDir.saveDir).toBe("C:\\Users\\demo\\Downloads\\Videos");
  });
});
