import { describe, expect, it, vi } from "vitest";
import { EVENTS, TypedEmitter } from "./events";

type TestEvents = {
  "downloads://updated": number[];
  "ui://new-download": null;
};

describe("TypedEmitter", () => {
  it("delivers payloads to subscribers of the matching event only", () => {
    const emitter = new TypedEmitter<TestEvents>();
    const onDownloads = vi.fn();
    const onNewDownload = vi.fn();
    emitter.on("downloads://updated", onDownloads);
    emitter.on("ui://new-download", onNewDownload);
    emitter.emit("downloads://updated", [1, 2]);
    expect(onDownloads).toHaveBeenCalledWith([1, 2]);
    expect(onNewDownload).not.toHaveBeenCalled();
  });

  it("unsubscribes cleanly and reports listener counts", () => {
    const emitter = new TypedEmitter<TestEvents>();
    const listener = vi.fn();
    const off = emitter.on("downloads://updated", listener);
    expect(emitter.listenerCount("downloads://updated")).toBe(1);
    off();
    expect(emitter.listenerCount("downloads://updated")).toBe(0);
    emitter.emit("downloads://updated", [3]);
    expect(listener).not.toHaveBeenCalled();
  });

  it("keeps notifying other listeners if one throws", () => {
    const emitter = new TypedEmitter<TestEvents>();
    const good = vi.fn();
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    emitter.on("ui://new-download", () => {
      throw new Error("boom");
    });
    emitter.on("ui://new-download", good);
    emitter.emit("ui://new-download", null);
    expect(good).toHaveBeenCalledTimes(1);
    errorSpy.mockRestore();
  });

  it("uses the event names from the backend contract", () => {
    expect(EVENTS).toEqual({
      downloadsUpdated: "downloads://updated",
      grabberUpdated: "grabber://updated",
      updateProgress: "update://progress",
      updateAvailable: "update://available",
      newDownload: "ui://new-download",
      confirmRequested: "confirm://requested",
      settingsUpdated: "settings://updated",
    });
  });
});
