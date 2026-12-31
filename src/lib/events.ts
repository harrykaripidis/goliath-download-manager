// Event names exchanged between the Tauri backend and the frontend (SPEC §4).

export const EVENTS = {
  downloadsUpdated: "downloads://updated",
  grabberUpdated: "grabber://updated",
  updateProgress: "update://progress",
  updateAvailable: "update://available",
  newDownload: "ui://new-download",
  confirmRequested: "confirm://requested",
  settingsUpdated: "settings://updated",
} as const;

export type EventName = (typeof EVENTS)[keyof typeof EVENTS];

export const ALL_EVENTS: EventName[] = Object.values(EVENTS);

export const EVENT_LABELS: Record<EventName, string> = {
  [EVENTS.downloadsUpdated]: "downloads updated",
  [EVENTS.grabberUpdated]: "link grabber updated",
  [EVENTS.updateProgress]: "update progress",
  [EVENTS.updateAvailable]: "update available",
  [EVENTS.newDownload]: "new download requested",
  [EVENTS.confirmRequested]: "download confirmation requested",
  [EVENTS.settingsUpdated]: "settings updated",
};

/** Small typed emitter used by the browser mock backend (and useful in tests). */
export class TypedEmitter<Events extends Record<string, unknown>> {
  private listeners = new Map<keyof Events, Set<(payload: never) => void>>();

  on<K extends keyof Events>(event: K, listener: (payload: Events[K]) => void): () => void {
    let set = this.listeners.get(event);
    if (!set) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(listener as (payload: never) => void);
    return () => {
      set?.delete(listener as (payload: never) => void);
    };
  }

  emit<K extends keyof Events>(event: K, payload: Events[K]): void {
    const set = this.listeners.get(event);
    if (!set) return;
    for (const listener of [...set]) {
      try {
        (listener as (p: Events[K]) => void)(payload);
      } catch (err) {
        console.error(`[events] listener for ${String(event)} failed`, err);
      }
    }
  }

  listenerCount<K extends keyof Events>(event: K): number {
    return this.listeners.get(event)?.size ?? 0;
  }

  clear(): void {
    this.listeners.clear();
  }
}
