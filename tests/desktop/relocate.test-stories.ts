import { defineStories } from "behoove";

export const relocate = defineStories({
  id: "relocate",
  title: "パスの付け替え",
  refs: ["docs/headless/design.md §8", "docs/ui-spec.md §2.7", "#88"],
  stories: {
    matchesWholeFoldersOnly: {
      title: "パスの付け替えの対象は、場所が付け替え元と同じか、そのフォルダの下にある曲だけで（付け替え元の末尾の区切りは無視）、フォルダ名の途中では一致しない（`D:\\Music` は `D:\\Musicals` に一致しない）",
    },
    ignoresCaseOnlyForWindowsPaths: {
      title: "付け替え元と曲の場所を比べるとき、Windows のパスは大文字小文字と `\\`・`/` の違いを無視し、Linux / macOS のパスは大文字小文字も区別する",
    },
    convertsSeparatorsAcrossPlatforms: {
      title: "Windows と Linux / macOS の間で付け替えるときは、残りの部分の区切りも付け替え先の形式に変える（`D:\\Music` を `/srv/music` に付け替えると、`D:\\Music\\A\\a.mp3` は `/srv/music/A/a.mp3` になる）",
    },
    skipsPathsUsedByOthers: {
      title: "付け替え先のパスが別の曲に使われている曲は、付け替えずに飛ばし、ほかの曲だけを付け替える",
    },
    rejectsInvalidPrefixes: {
      title: "付け替え元が空か相対パスのとき、または付け替え元と付け替え先が同じとき（末尾の区切りの違いは無視）は、付け替えずにエラーにする",
    },
    previewReportsWithoutWriting: {
      title: "付け替えのプレビューは、一致した曲数・付け替え先にファイルがある曲数と無い曲数・飛ばす曲数・付け替え例を出すだけで、ライブラリを書き換えない",
    },
    applyNeedsFreshPreview: {
      title: "パスの付け替えの適用ボタンは、プレビューしたあと、付け替え元と付け替え先の入力を変えていない間だけ押せる",
    },
    updatesLocationAndMissingState: {
      title: "パスを付け替えると、曲の場所が付け替え先のパスになり、そこにファイルがあるかどうかでリンク切れの状態も更新される",
    },
    leavesFilesInPlace: {
      title: "パスの付け替えは、曲の参照先だけを書き換え、ファイルは動かさない",
    },
    rewritesOrganizeRootToo: {
      title: "パスの付け替えでは、整理先フォルダも付け替え元の下にあれば一緒に書き換え、外にあれば変えない",
    },
    apiIsAdminOnlyAndPreviewsByDefault: {
      title: "パスの付け替えの API は、この PC から管理用シークレットを付けたときだけ使え、`dryRun: false` を明示しない限りプレビューになり、ライブラリを書き換えない",
    },
  },
});
