import { vi } from "vitest";

export function stubPasteEvent(): void {
  // jsdom does not implement these clipboard constructors.
  vi.stubGlobal("DataTransfer", class {
    private readonly data = new Map<string, string>();
    readonly files = [];

    get types(): string[] {
      return [...this.data.keys()];
    }

    setData(type: string, text: string): void {
      this.data.set(type, text);
    }

    getData(type: string): string {
      return this.data.get(type) ?? "";
    }
  });
  vi.stubGlobal("ClipboardEvent", class extends Event {
    readonly clipboardData: DataTransfer | null;

    constructor(type: string, init: ClipboardEventInit) {
      super(type, init);
      this.clipboardData = init.clipboardData ?? null;
    }
  });
}
