//! AppleScript の用語と、再生の操作・状態の対応 (OS に触れない部分)。
//! コードは `macos/Crateforge.sdef` と一致させる (下のテストが確かめる)。

use crate::smtc::{MediaAction, NowPlaying};

/// 4 文字のコード (`FourCharCode`)。
pub const fn four_cc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

/// コマンドの Apple イベントの ID (sdef の `code` の後ろ 4 文字) と操作。
const COMMANDS: &[(&[u8; 4], MediaAction)] = &[
    (b"PlPs", MediaAction::Toggle),
    (b"Play", MediaAction::Play),
    (b"Paus", MediaAction::Pause),
    (b"Next", MediaAction::Next),
    (b"Prev", MediaAction::Previous),
];

pub fn action_for_event(event_id: u32) -> Option<MediaAction> {
    COMMANDS
        .iter()
        .find(|(code, _)| four_cc(code) == event_id)
        .map(|(_, action)| *action)
}

/// `player state` の値 (sdef の列挙のコード)。
pub fn player_state(np: &NowPlaying) -> u32 {
    four_cc(match (np.track_id, np.is_playing) {
        (None, _) => b"kPSS",
        (Some(_), true) => b"kPSP",
        (Some(_), false) => b"kPSp",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SDEF: &str = include_str!("../../macos/Crateforge.sdef");

    /// sdef の、コードを持つ要素の名前。
    fn name_of(code: &str) -> Option<&'static str> {
        let line = SDEF
            .lines()
            .find(|l| l.contains(&format!("code=\"{code}\"")))?;
        line.split("name=\"").nth(1)?.split('"').next()
    }

    #[test]
    fn commands_match_the_dictionary() {
        let expected = [
            ("PlPs", "playpause", MediaAction::Toggle),
            ("Play", "play", MediaAction::Play),
            ("Paus", "pause", MediaAction::Pause),
            ("Next", "next track", MediaAction::Next),
            ("Prev", "previous track", MediaAction::Previous),
        ];
        assert_eq!(COMMANDS.len(), expected.len());
        for (code, name, action) in expected {
            assert_eq!(name_of(&format!("hook{code}")), Some(name));
            let bytes: [u8; 4] = code.as_bytes().try_into().unwrap();
            assert_eq!(action_for_event(four_cc(&bytes)), Some(action));
        }
        assert_eq!(SDEF.matches("<command ").count(), expected.len());
        assert_eq!(action_for_event(four_cc(b"quit")), None);
    }

    #[test]
    fn player_state_matches_the_dictionary() {
        let mut np = NowPlaying::default();
        let state = |np: &NowPlaying| {
            let code = player_state(np).to_be_bytes();
            name_of(std::str::from_utf8(&code).unwrap())
        };
        assert_eq!(state(&np), Some("stopped"));
        np.track_id = Some(-1);
        assert_eq!(state(&np), Some("paused"));
        np.is_playing = true;
        assert_eq!(state(&np), Some("playing"));
    }

    #[test]
    fn the_bundle_ships_the_dictionary() {
        let plist = include_str!("../../Info.plist");
        assert!(plist.contains("<key>OSAScriptingDefinition</key>\n\t<string>Crateforge.sdef<"));
        assert!(plist.contains("<key>NSAppleScriptEnabled</key>\n\t<true/>"));
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.macos.conf.json")).unwrap();
        assert_eq!(
            conf["bundle"]["macOS"]["files"]["Resources/Crateforge.sdef"],
            "macos/Crateforge.sdef"
        );
    }
}
