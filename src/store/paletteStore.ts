// コマンドパレット (Ctrl/Cmd+K, #130) の開閉だけを持つ小さなストア。
//
// - クエリ・選択位置・段 (二段階のコマンド) は CommandPalette の中の state に持つ。
//   App が持つと、パレットでの 1 打鍵・↑↓・ホバーのたびに App から下が全部描き直されるため。
// - 開閉は App のキー処理 (Ctrl/Cmd+K) と、パレットの外のキー処理 (TriagePanel の capture など、
//   パレットが開いている間はキーを受けない) から読むので、React の state ではなくストアに置く。
// - 永続化しない (useStore の persist に混ぜない)。

import { create } from "zustand";

interface PaletteStore {
  open: boolean;
  setOpen: (open: boolean) => void;
}

export const usePaletteStore = create<PaletteStore>((set) => ({
  open: false,
  setOpen: (open) => set({ open }),
}));

export const isPaletteOpen = (): boolean => usePaletteStore.getState().open;
export const openPalette = (): void => usePaletteStore.getState().setOpen(true);
export const closePalette = (): void => usePaletteStore.getState().setOpen(false);
