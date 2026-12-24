import { defineStories } from "behoove";

export const activity = defineStories({
  id: "activity",
  title: "操作履歴: 記録と取り消し",
  refs: ["docs/activity/design.md", "docs/ui-spec.md §4.6", "#126"],
  stories: {
    oneEntryPerOperation: {
      title: "1 回の操作は、複数曲の一括編集でも母艦への書き戻しでも 1 件の履歴になり、API は 1 リクエストごとに出所「API」の 1 件になる",
    },
    recordsOnlyActualChanges: {
      title: "履歴には、実際に変わった曲と項目だけを変更前と変更後の値つきで残し、何も変わらなかった操作は残さない（Tags の追加では、既に付いていた曲を含めない）",
    },
    followUpChangesMerge: {
      title: "Get Info の保存のように 1 回の操作で続けて行った変更は、同じ出所で 2 分以内なら 1 件の履歴に合流し、元に戻すとまとめて操作の前の値に戻る",
    },
    changesAfterUndoStartNewEntry: {
      title: "1 回の操作の途中で元に戻したら、残りの変更は取り消し済みの記録に合流せず、新しい 1 件として残る",
    },
    interruptedWritebackIsRecorded: {
      title: "母艦への書き戻しが途中で失敗しても、それまでに成立した変更は履歴に残る",
    },
    trackChangesUndo: {
      title: "曲の情報の編集（Key の上書き・並べ替え用の読みを含む）、評価、Tags の追加と削除は、元に戻すと変更前の値に戻る",
    },
    undoRestoresFileTags: {
      title: "曲の情報の編集を元に戻すと、ファイルのタグも編集前の値に戻る（編集前に空だった年やトラック番号は、ファイルのタグでも空に戻る）",
      deviation: {
        current: "編集前に空だった年・トラック番号・ディスク番号などは、ライブラリでは空に戻るが、ファイルのタグには編集後の値が残る",
      },
    },
    undoWritesOnlyRecordedTags: {
      title: "評価だけの変更を元に戻すときはファイルを書き換えず、ジャンルタグの操作を元に戻すときはジャンルのタグだけを書く",
    },
    playlistChangesUndo: {
      title: "プレイリストの曲の追加・削除・並べ替え・全置換、名前の変更、スマート条件の変更は、元に戻すと変更前の状態に戻る",
    },
    createdPlaylistUndo: {
      title: "作成したプレイリストは、曲・スマート条件・名前が作成したときのまま（作成と同じ操作で入れた曲を含む）なら元に戻すと消え、変わっていたら消さずに衝突にする",
    },
    deletedPlaylistRestored: {
      title: "単体のプレイリスト（フォルダ以外）を削除しても、元に戻すと同じ persistent ID・親フォルダ・曲順で復元し（取り込みや同期で来たものは、自作扱いにせずに戻す）、親フォルダが消えていたら衝突にする",
    },
    resolvesTracksByPersistentId: {
      title: "記録したあとに再取り込みなどで曲の番号（trackId）が振り直されていても、persistent ID で同じ曲を見分けて、曲の変更とプレイリストの曲順を元に戻す",
    },
    pulledValuesUndo: {
      title: "母艦への書き戻しは、手元へ取り込んだ値だけを通常の編集と同じく元に戻せ、母艦へ送った分は戻さずに「母艦へ送信済み」の衝突にする（取り込みが無い書き戻しは、戻せない記録にする）",
    },
    recordOnlyOperations: {
      title: "アートワークの設定、フォルダの削除、曲の削除、母艦への曲・解析の送信、退避は、履歴に残るが元に戻せない",
    },
    undoIsFinal: {
      title: "元に戻すと「取り消し」の履歴が 1 件増えて元の記録は取り消し済みになり、どちらの記録ももう一度は戻せない（やり直しは無い）",
    },
    over5000IsNotUndoable: {
      title: "曲の変更は、対象が 5000 曲を超えると変更前の値を保存せず戻せない記録にし、5000 曲ちょうどまでは 1 曲で何項目変えても戻せる",
      deviation: {
        current: "対象の曲数ではなく変更の数（曲 × 項目。整理で動いたファイルも 1 件）を数えるので、2501 曲の 2 項目を変えただけで戻せない記録になる",
      },
    },
    conflictRejectsByDefault: {
      title: "戻す対象がその後に変わったか消えていたら、何も書き換えずに衝突した項目の一覧（対象・項目・記録時の値・現在の値）を返し、「衝突しない分だけ戻す」を選んだときだけ、食い違わない項目を戻す",
    },
    organizedMoveUndo: {
      title: "元に戻すときは整理をやり直さず、その編集で動いたファイルだけを元のパスそのものへ戻す",
    },
    movedFileConflicts: {
      title: "整理で動いたファイルが、その後にさらに動いたか、アプリの外で変えられたか、元の場所に別のファイルがあるときは、動かさずに衝突にする（Crateforge 自身のタグの書き戻しと、大文字小文字だけの改名は衝突にしない）",
    },
    metadataConflictKeepsFile: {
      title: "整理でファイルが動いた曲は、曲名などの情報が 1 つでも衝突したら、「衝突しない分だけ戻す」を選んでもファイルを今の場所に残し、衝突しない情報だけを戻す",
    },
    relinkUndo: {
      title: "「ファイルの場所を指定…」を元に戻すと、参照先が記録時のままで元のファイルが残っているときだけ参照先が戻り、ファイルは動かない（元のファイルが無かった付け直しは、戻せない記録にする）",
    },
    undoIsAtomic: {
      title: "元に戻す途中でライブラリの書き換えに失敗したら、ライブラリもファイルの場所も元に戻す前のままにし、その記録はもう一度戻せる",
    },
    retentionLimits: {
      title: "履歴は出所（デスクトップ / API / 同期）ごとに最新 1000 件・90 日分を残し、記録するときに古いものから消す（API の大量の記録がデスクトップの履歴を押し出さない）",
    },
    lanCannotUndo: {
      title: "LAN からは履歴の一覧と詳細を読めるが、元に戻す API（`POST /api/activity/{id}/undo`）は 403 になる",
    },
  },
});
