//! タスクバーのボタンの判断部分 (OS の API に触れない純粋なロジック)。

use super::glyph::Glyph;
use crate::smtc::{MediaAction, NowPlaying, LABEL_NEXT, LABEL_PREVIOUS};

/// `WM_COMMAND` の通知コード。タスクバーのボタンが押された (`THBN_CLICKED`)。
const THBN_CLICKED: u16 = 0x1800;

/// ボタン 1 つ分の内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Button {
    pub id: u16,
    pub glyph: Glyph,
    pub tooltip: &'static str,
}

/// ボタンの ID と操作。並び順も兼ねる。
const ACTIONS: [(u16, MediaAction); 3] = [
    (1, MediaAction::Previous),
    (2, MediaAction::Toggle),
    (3, MediaAction::Next),
];

/// 今の状態で出すボタン (左から)。
pub fn buttons(np: &NowPlaying) -> [Button; 3] {
    ACTIONS.map(|(id, action)| {
        let (glyph, tooltip) = match action {
            MediaAction::Previous => (Glyph::Previous, LABEL_PREVIOUS),
            MediaAction::Next => (Glyph::Next, LABEL_NEXT),
            _ if np.is_playing => (Glyph::Pause, np.toggle_label()),
            _ => (Glyph::Play, np.toggle_label()),
        };
        Button { id, glyph, tooltip }
    })
}

/// `WM_COMMAND` の `wParam` を操作に対応付ける。タスクバーのボタンでなければ `None`。
pub fn clicked_action(wparam: usize) -> Option<MediaAction> {
    let (id, code) = (wparam as u16, (wparam >> 16) as u16);
    if code != THBN_CLICKED {
        return None;
    }
    ACTIONS.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
}

/// 絵柄の色 (RGB)。プレビューの背景はシステムのテーマに従うので、明るければ濃い色にする。
pub fn glyph_color(light_theme: bool) -> [u8; 3] {
    if light_theme {
        [0x1f, 0x1f, 0x1f]
    } else {
        [0xff, 0xff, 0xff]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_button_follows_playing_state() {
        let mut np = NowPlaying::default();
        let stopped = buttons(&np);
        assert_eq!(
            stopped.map(|b| b.glyph),
            [Glyph::Previous, Glyph::Play, Glyph::Next]
        );
        assert_eq!(stopped.map(|b| b.tooltip), ["前の曲", "再生", "次の曲"]);
        np.track_id = Some(1);
        np.is_playing = true;
        let playing = buttons(&np);
        assert_eq!(playing[1].glyph, Glyph::Pause);
        assert_eq!(playing[1].tooltip, "一時停止");
        // ID は状態で変わらない (後から差し替えられるのは同じ ID のボタンだけ)。
        assert_eq!(stopped.map(|b| b.id), playing.map(|b| b.id));
    }

    #[test]
    fn glyphs_contrast_with_the_system_theme() {
        assert!(glyph_color(true).iter().all(|c| *c < 0x40));
        assert!(glyph_color(false).iter().all(|c| *c > 0xc0));
    }

    #[test]
    fn clicks_map_to_actions() {
        let click = |id: usize| clicked_action(0x1800 << 16 | id);
        assert_eq!(click(1), Some(MediaAction::Previous));
        assert_eq!(click(2), Some(MediaAction::Toggle));
        assert_eq!(click(3), Some(MediaAction::Next));
        assert_eq!(click(4), None);
        // メニュー (コード 0) やアクセラレータ (コード 1) の WM_COMMAND は扱わない。
        assert_eq!(clicked_action(2), None);
        assert_eq!(clicked_action(1 << 16 | 2), None);
    }
}
