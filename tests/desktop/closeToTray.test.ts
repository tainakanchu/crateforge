import { describe, expect, it } from "vitest";
import { closeToTrayView } from "../../src/lib/closeToTray.ts";

describe("closeToTrayView (#324)", () => {
  it("shows the saved setting in a normal launch", () => {
    expect(closeToTrayView({ enabled: true, trayActive: true, serverRole: false })).toEqual({
      on: true,
      disabled: false,
      note: null,
    });
    expect(closeToTrayView({ enabled: false, trayActive: false, serverRole: false })).toEqual({
      on: false,
      disabled: false,
      note: null,
    });
  });

  it("explains that closing quits when the tray icon could not be created", () => {
    const v = closeToTrayView({ enabled: true, trayActive: false, serverRole: false });
    expect(v.on).toBe(true);
    expect(v.disabled).toBe(false);
    expect(v.note).toContain("閉じると終了");
  });

  it("is always on and locked while running as the server", () => {
    const v = closeToTrayView({ enabled: false, trayActive: true, serverRole: true });
    expect(v).toMatchObject({ on: true, disabled: true });
    expect(v.note).toContain("crateforge --server");
  });

  it("is disabled while loading", () => {
    expect(closeToTrayView(null).disabled).toBe(true);
  });
});
