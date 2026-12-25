import { defineStories } from "behoove";

export const organize = defineStories({
  id: "organize",
  title: "整理（ファイルの配置と移動）",
  refs: ["docs/ui-spec.md §2.7, §4.1", "website/src/content/docs/guide/import.md"],
  stories: {
    importCopiesIntoRoot: {
      title: "整理先フォルダを設定していると、取り込んだファイルは整理先の下へコピーされ、元のファイルはそのまま残る",
    },
    importUsesAlbumArtistFolder: {
      title: "取り込んだファイルは、タグのアルバムアーティストとアルバムで決まる `<整理先>/<アルバムアーティスト>/<アルバム>/` に置かれる",
      deviation: {
        current: "取り込みではアルバムアーティストのタグを読まず、アーティスト名のフォルダ（`<整理先>/<アーティスト>/<アルバム>/`）に置く",
      },
    },
    importStaysInPlaceWithoutRoot: {
      title: "整理先フォルダが未設定のときは、取り込んだファイルをコピーせず、元の場所のまま参照する",
    },
    importAvoidsSameName: {
      title: "取り込んだファイルを整理先へコピーするとき、同じ名前の別のファイルがあれば、上書きせずに連番を付けた名前で置く",
    },
    editMovesAndRenames: {
      title: "整理先フォルダを設定していると、曲を編集したとき（API でも）、ファイルは編集後の情報に合わせて `<整理先>/<アルバムアーティスト>/<アルバム>/` へ移動・リネームされ、曲の場所も新しいパスになる",
    },
    editAvoidsSameName: {
      title: "曲の編集でファイルが移動するとき、移動先に同じ名前の別のファイルがあれば、上書きせずに連番を付けた名前にする",
    },
    compilationsFolder: {
      title: "ライブラリで「コンピレーション」が付いている曲を整理するときは、アルバムアーティストのフォルダではなく `<整理先>/Compilations/<アルバム>/` に置く",
    },
    editWithoutRootKeepsFile: {
      title: "整理先フォルダが未設定のときは、曲を編集してもファイルは動かず、タグだけが書き戻される",
    },
    moveFailureKeepsEdit: {
      title: "曲の編集に伴うファイルの移動に失敗しても、編集は成功のままで、API の応答の `relocateFailed` で知らせる",
    },
    settingRootMovesNothing: {
      title: "整理先フォルダを設定しただけでは、既存のファイルは移動しない",
    },
    detectsRootFromTrackPaths: {
      title: "整理先フォルダの自動検出は、既存の曲のパスから、アーティストのフォルダが並ぶ親フォルダを整理先と推定する（Podcasts などの曲が少し混ざっていても、一つ上のフォルダにはしない）",
    },
  },
});
