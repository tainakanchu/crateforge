//! Dock のメニューの中身 (OS に触れない部分)。

use crate::smtc::{MediaAction, NowPlaying, LABEL_NEXT, LABEL_PREVIOUS};

/// 今の曲の下に、上から並べる操作。番号 (`tag`) はこの並びの位置。
const ACTIONS: [MediaAction; 3] = [
    MediaAction::Toggle,
    MediaAction::Previous,
    MediaAction::Next,
];

/// 操作の項目の (番号, 表示)。先頭は再生中かどうかで「一時停止」か「再生」。
pub fn action_items(np: &NowPlaying) -> [(isize, &'static str); 3] {
    [(0, np.toggle_label()), (1, LABEL_PREVIOUS), (2, LABEL_NEXT)]
}

/// 選ばれた項目の番号に対応する操作。
pub fn action_for_tag(tag: isize) -> Option<MediaAction> {
    ACTIONS.get(usize::try_from(tag).ok()?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_and_tags_agree() {
        let mut np = NowPlaying::default();
        let labels = |np: &NowPlaying| {
            action_items(np)
                .map(|(tag, label)| (label, action_for_tag(tag).unwrap()))
                .to_vec()
        };
        assert_eq!(
            labels(&np),
            [
                ("再生", MediaAction::Toggle),
                ("前の曲", MediaAction::Previous),
                ("次の曲", MediaAction::Next),
            ]
        );
        np.is_playing = true;
        assert_eq!(labels(&np)[0], ("一時停止", MediaAction::Toggle));
    }

    #[test]
    fn unknown_tags_do_nothing() {
        assert_eq!(action_for_tag(-1), None);
        assert_eq!(action_for_tag(3), None);
    }
}
