// 設定 › 再生 › 出力デバイス の選択肢 (#170 / #203)。
//
// 同名のデバイスが複数あっても区別できるよう、選択肢の値は ID (無ければ名前) から作る。
// 保存済みの選択は Rust の `pick_device` と同じ順 (ID → 名前の完全一致 → 大文字小文字・
// 前後空白を無視した名前、同名が複数なら先頭) で一覧と突き合わせる。
import type { OutputDeviceRef, OutputDevicesState } from "../api/playback";

export interface OutputDeviceOption {
  /// <option> の value (一覧内で一意)。"" はシステム既定。
  value: string;
  label: string;
  /// 選んだときに set_output_device へ渡すデバイス (null = システム既定)。
  device: OutputDeviceRef | null;
}

export const SYSTEM_DEFAULT_VALUE = "";
const MISSING_VALUE = "missing:";

function optionValue(d: OutputDeviceRef): string {
  return d.id ? `id:${d.id}` : `name:${d.name}`;
}

/// 保存済みの選択に当たるデバイスの添字 (無ければ -1)。
export function pickDevice(saved: OutputDeviceRef, devices: readonly OutputDeviceRef[]): number {
  if (saved.id) {
    const i = devices.findIndex((d) => d.id === saved.id);
    if (i >= 0) return i;
  }
  const name = saved.name.trim();
  if (!name) return -1;
  const exact = devices.findIndex((d) => d.name === saved.name);
  if (exact >= 0) return exact;
  const folded = name.toLowerCase();
  return devices.findIndex((d) => d.name.trim().toLowerCase() === folded);
}

/// 選択肢と、いま選ばれている value。
export function outputDeviceOptions(state: OutputDevicesState | null): {
  options: OutputDeviceOption[];
  value: string;
} {
  const devices = state?.devices ?? [];
  const def = devices.find((d) => d.isDefault);
  const options: OutputDeviceOption[] = [
    {
      value: SYSTEM_DEFAULT_VALUE,
      label: `システム既定${def ? `（${def.name}）` : ""}`,
      device: null,
    },
  ];
  const seen = new Map<string, number>();
  for (const d of devices) {
    // 同名の 2 台目以降は「名前 (2)」のように番号を付けて区別する。
    const n = (seen.get(d.name) ?? 0) + 1;
    seen.set(d.name, n);
    options.push({
      value: optionValue(d),
      label: n > 1 ? `${d.name} (${n})` : d.name,
      device: { id: d.id, name: d.name },
    });
  }
  const selected = state?.selected ?? null;
  if (!selected) return { options, value: SYSTEM_DEFAULT_VALUE };
  const i = pickDevice(selected, devices);
  if (i >= 0) return { options, value: options[i + 1].value };
  // 選んだデバイスがいま見えない (抜かれている)。選択は保持しているので「未接続」で出す。
  const missing: OutputDeviceOption = {
    value: MISSING_VALUE + optionValue(selected),
    label: `${selected.name}（未接続）`,
    device: selected,
  };
  options.push(missing);
  return { options, value: missing.value };
}
