import { describe, expect, it } from "vitest";
import type { OutputDevicesState } from "../../src/api/playback.ts";
import { outputDeviceOptions, pickDevice } from "../../src/lib/outputDevices.ts";

const twins: OutputDevicesState = {
  devices: [
    { id: "wasapi:A", name: "USB Audio", isDefault: false },
    { id: "wasapi:B", name: "USB Audio", isDefault: true },
    { id: null, name: "Speakers", isDefault: false },
  ],
  selected: null,
  active: null,
};

describe("pickDevice (#203)", () => {
  it("prefers the id, then the exact name, then a case-insensitive name", () => {
    expect(pickDevice({ id: "wasapi:B", name: "USB Audio" }, twins.devices)).toBe(1);
    expect(pickDevice({ id: null, name: "USB Audio" }, twins.devices)).toBe(0);
    expect(pickDevice({ id: "wasapi:gone", name: " speakers " }, twins.devices)).toBe(2);
    expect(pickDevice({ id: "wasapi:gone", name: "Booth" }, twins.devices)).toBe(-1);
    expect(pickDevice({ id: null, name: "  " }, twins.devices)).toBe(-1);
  });
});

describe("outputDeviceOptions (#203)", () => {
  it("lists same-name devices separately with unique values", () => {
    const { options, value } = outputDeviceOptions(twins);
    expect(value).toBe("");
    expect(options.map((o) => o.label)).toEqual([
      "システム既定（USB Audio）",
      "USB Audio",
      "USB Audio (2)",
      "Speakers",
    ]);
    expect(new Set(options.map((o) => o.value)).size).toBe(options.length);
    expect(options[2].device).toEqual({ id: "wasapi:B", name: "USB Audio" });
    expect(options[0].device).toBeNull();
  });

  it("selects the saved device by id", () => {
    const { options, value } = outputDeviceOptions({
      ...twins,
      selected: { id: "wasapi:B", name: "USB Audio" },
    });
    expect(options.find((o) => o.value === value)?.label).toBe("USB Audio (2)");
  });

  it("selects an old name-only setting by name", () => {
    const { options, value } = outputDeviceOptions({
      ...twins,
      selected: { id: null, name: "USB Audio" },
    });
    expect(options.find((o) => o.value === value)?.device).toEqual({
      id: "wasapi:A",
      name: "USB Audio",
    });
  });

  it("keeps a disconnected selection as a (未接続) option", () => {
    const selected = { id: "wasapi:C", name: "Booth" };
    const { options, value } = outputDeviceOptions({ ...twins, selected });
    const opt = options.find((o) => o.value === value);
    expect(opt?.label).toBe("Booth（未接続）");
    expect(opt?.device).toEqual(selected);
    expect(options).toHaveLength(5);
  });

  it("works before the state is loaded or with no devices", () => {
    expect(outputDeviceOptions(null)).toEqual({
      options: [{ value: "", label: "システム既定", device: null }],
      value: "",
    });
  });
});
