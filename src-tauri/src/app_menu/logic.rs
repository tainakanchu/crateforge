//! macOS のメニューバーの中身と、項目の id の対応 (OS に触れない部分)。
//!
//! 画面の操作 (設定・ビューの切り替え・取り込みなど) は、フロントのコマンド
//! (`src/commands/registry.ts` の `CommandId`) をそのまま使う。ここの `command` が登録済みの
//! コマンドで、キー表記がフロントのショートカットと同じであることは `tests/desktop/appMenu.test.ts`
//! がこのファイルを読んで確かめる (`item("id", "表示", Some("キー"))` の形を変えないこと)。

use crate::smtc::MediaAction;

/// メニューバーの項目の id の接頭辞。メニューの通知はトレイのメニューと同じ入口
/// (`desktop_mode::on_menu_event`) に届くので、トレイの id とぶつからないようにする。
pub const ID_PREFIX: &str = "menubar:";
/// フロントのコマンドを実行する項目の id の接頭辞 (後ろはコマンドの id)。
const COMMAND_PREFIX: &str = "menubar:command:";

pub const ID_TOGGLE: &str = "menubar:playback:toggle";
pub const ID_PREVIOUS: &str = "menubar:playback:previous";
pub const ID_NEXT: &str = "menubar:playback:next";
pub const ID_CLOSE_WINDOW: &str = "menubar:window:close";
pub const ID_MAIN_WINDOW: &str = "menubar:window:main";
pub const ID_ASSIST_WINDOW: &str = "menubar:window:assist";
pub const ID_USER_GUIDE: &str = "menubar:help:guide";

/// フロントのコマンドを実行する項目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandItem {
    /// フロントの `CommandId`。
    pub command: &'static str,
    pub label: &'static str,
    /// キー。フロントでも同じキーで同じコマンドが動くものだけに付ける (WebView が先にキーを受けて
    /// `preventDefault` するので、ウィンドウがあるときはフロント側だけが動く。二重には動かない)。
    /// 文字入力を奪わないよう、必ず Cmd を付ける。
    pub accelerator: Option<&'static str>,
}

impl CommandItem {
    pub fn id(&self) -> String {
        format!("{COMMAND_PREFIX}{}", self.command)
    }
}

const fn item(
    command: &'static str,
    label: &'static str,
    accelerator: Option<&'static str>,
) -> CommandItem {
    CommandItem {
        command,
        label,
        accelerator,
    }
}

/// アプリのメニュー。
pub const SETTINGS: CommandItem = item("openSettings", "設定…", Some("CmdOrCtrl+,"));

// メニューの中の区切り線ごとに分ける。

/// 「ファイル」。
pub const FILE: &[&[CommandItem]] = &[
    &[
        item("importFiles", "ファイルを追加…", None),
        item("importFolders", "フォルダを追加…", None),
        item("ripCd", "CD を取り込む…", None),
        item("importM3u", "M3U プレイリストを取り込む…", None),
        item("importItunesXml", "iTunes XML を取り込む…", None),
    ],
    &[
        item("newPlaylist", "新規プレイリスト", None),
        item("newSmartPlaylist", "新規スマートプレイリスト", None),
        item("newFolder", "新規フォルダ", None),
    ],
    &[
        item("usbExport", "USB に書き出し", None),
        item("exportItunesXml", "iTunes XML に書き出し", None),
    ],
];

/// 「編集」の、OS の標準の項目 (取り消す・コピーなど) より下。
pub const EDIT: &[&[CommandItem]] = &[
    &[
        item("undo", "直前の操作を元に戻す", None),
        item("openActivity", "操作の履歴…", None),
    ],
    &[item("focusSearch", "検索", Some("CmdOrCtrl+f"))],
];

/// 「再生」の、再生 / 一時停止・前の曲・次の曲より下。フロントの状態 (ストア) を切り替えるので、
/// メインウィンドウが無いあいだは選べない。ほかの項目と違い、ウィンドウを前面に出さない。
pub const PLAYBACK_MODES: &[CommandItem] = &[
    item("toggleShuffle", "シャッフル切り替え", None),
    item("cycleRepeat", "リピート切り替え", None),
];

/// 「表示」。
pub const VIEW: &[&[CommandItem]] = &[
    &[
        item("goLibrary", "すべての曲", Some("CmdOrCtrl+l")),
        item("goInbox", "Inbox", None),
        item("goArtists", "アーティスト", None),
        item("goRecent", "最近再生した曲", None),
        item("goHistory", "セット履歴", None),
    ],
    &[
        item("showList", "リスト表示", None),
        item("showAlbums", "アルバム表示", None),
        item("showTrackWall", "トラックウォール表示", None),
    ],
    &[
        // フロントが、出ていれば hideRightPane に読み替える (src/lib/appMenu.ts)。
        // Cmd+] は「表示」だけで隠さないので、キーは付けない。
        item("toggleRightPane", "右ペインを表示 / 隠す", None),
        item("railNow", "再生中タブ", Some("CmdOrCtrl+1")),
        item("railNext", "次に再生タブ", Some("CmdOrCtrl+2")),
        item("railCrate", "Crate タブ", Some("CmdOrCtrl+3")),
        item("railSimilar", "似た曲タブ", Some("CmdOrCtrl+4")),
    ],
];

/// 「ヘルプ」。
pub const HELP: CommandItem = item("openShortcutHelp", "キーボードショートカット一覧", None);

/// フロントのコマンドを実行する項目をすべて。
pub fn command_items() -> impl Iterator<Item = &'static CommandItem> {
    [&SETTINGS, &HELP]
        .into_iter()
        .chain(FILE.iter().chain(EDIT).chain(VIEW).copied().flatten())
        .chain(PLAYBACK_MODES)
}

/// 項目が選ばれたときにすること。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    /// 再生の操作。ウィンドウが無くても動く。
    Media(MediaAction),
    /// フロントのコマンド。`show_window` なら先にメインウィンドウを前面に出す (無ければ作る)。
    Command {
        command: &'static str,
        show_window: bool,
    },
    CloseWindow,
    ShowMainWindow,
    OpenAssist,
    OpenUserGuide,
}

/// メニューバーの項目の id か (トレイのメニューなら false)。
pub fn is_menu_bar_id(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

pub fn action_for_id(id: &str) -> Option<MenuAction> {
    if let Some(command) = id.strip_prefix(COMMAND_PREFIX) {
        return command_items()
            .find(|i| i.command == command)
            .map(|i| MenuAction::Command {
                command: i.command,
                show_window: !PLAYBACK_MODES.contains(i),
            });
    }
    Some(match id {
        ID_TOGGLE => MenuAction::Media(MediaAction::Toggle),
        ID_PREVIOUS => MenuAction::Media(MediaAction::Previous),
        ID_NEXT => MenuAction::Media(MediaAction::Next),
        ID_CLOSE_WINDOW => MenuAction::CloseWindow,
        ID_MAIN_WINDOW => MenuAction::ShowMainWindow,
        ID_ASSIST_WINDOW => MenuAction::OpenAssist,
        ID_USER_GUIDE => MenuAction::OpenUserGuide,
        _ => return None,
    })
}

/// フロントへコマンドを渡す窓口。ウィンドウを開いた直後はフロントがまだ聞いていないので、
/// 準備ができるまで溜める (最後に選んだものだけ。続けて選んでも、開いたあとに実行するのは 1 つ)。
#[derive(Debug, Default)]
pub struct CommandGate {
    frontend_ready: bool,
    pending: Option<&'static str>,
}

impl CommandGate {
    /// 選ばれたコマンド。すぐフロントへ送るなら `Some` を返す (溜めたなら `None`)。
    pub fn offer(&mut self, command: &'static str) -> Option<&'static str> {
        if self.frontend_ready {
            return Some(command);
        }
        self.pending = Some(command);
        None
    }

    /// フロントが購読を始めた。溜めていたコマンドを返し、以後は [`offer`](Self::offer) がすぐ返す。
    pub fn frontend_ready(&mut self) -> Option<&'static str> {
        self.frontend_ready = true;
        self.pending.take()
    }

    /// メインウィンドウが無くなった。
    pub fn frontend_gone(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_item_resolves_to_its_command() {
        for i in command_items() {
            assert_eq!(
                action_for_id(&i.id()),
                Some(MenuAction::Command {
                    command: i.command,
                    show_window: !matches!(i.command, "toggleShuffle" | "cycleRepeat"),
                }),
                "{}",
                i.command
            );
        }
    }

    #[test]
    fn command_items_are_unique() {
        let mut commands: Vec<_> = command_items().map(|i| i.command).collect();
        let mut keys: Vec<_> = command_items().filter_map(|i| i.accelerator).collect();
        let (n, k) = (commands.len(), keys.len());
        commands.sort_unstable();
        commands.dedup();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(commands.len(), n);
        assert_eq!(keys.len(), k);
    }

    #[test]
    fn accelerators_always_need_cmd() {
        // 修飾キーの無いキーを付けると、入力欄の文字を奪う。
        for i in command_items() {
            if let Some(key) = i.accelerator {
                let key = key.strip_prefix("CmdOrCtrl+").expect(i.command);
                assert_eq!(key.chars().count(), 1, "{}", i.command);
                // muda は大文字を Shift 付きのキーとして扱いうる。
                assert_eq!(key, key.to_lowercase(), "{}", i.command);
            }
        }
    }

    #[test]
    fn playback_items_use_the_media_queue() {
        assert_eq!(
            action_for_id(ID_TOGGLE),
            Some(MenuAction::Media(MediaAction::Toggle))
        );
        assert_eq!(
            action_for_id(ID_PREVIOUS),
            Some(MenuAction::Media(MediaAction::Previous))
        );
        assert_eq!(
            action_for_id(ID_NEXT),
            Some(MenuAction::Media(MediaAction::Next))
        );
    }

    #[test]
    fn tray_ids_are_not_menu_bar_ids() {
        for id in ["track", "toggle", "previous", "next", "open", "quit"] {
            assert!(!is_menu_bar_id(id));
            assert_eq!(action_for_id(id), None);
        }
        for id in [
            ID_TOGGLE,
            ID_PREVIOUS,
            ID_NEXT,
            ID_CLOSE_WINDOW,
            ID_MAIN_WINDOW,
            ID_ASSIST_WINDOW,
            ID_USER_GUIDE,
        ] {
            assert!(is_menu_bar_id(id));
            assert!(action_for_id(id).is_some());
        }
        assert!(command_items().all(|i| is_menu_bar_id(&i.id())));
        assert_eq!(action_for_id("menubar:command:deleteTracks"), None);
    }

    #[test]
    fn commands_wait_for_the_frontend() {
        let mut gate = CommandGate::default();
        assert_eq!(gate.offer("goInbox"), None);
        assert_eq!(gate.offer("openSettings"), None);
        // 最後に選んだものだけを 1 回渡す。
        assert_eq!(gate.frontend_ready(), Some("openSettings"));
        assert_eq!(gate.frontend_ready(), None);
        assert_eq!(gate.offer("goInbox"), Some("goInbox"));
        // 閉じたら、次のフロントを待つ。前のウィンドウで溜めた分は持ち越さない。
        gate.frontend_gone();
        assert_eq!(gate.frontend_ready(), None);
        gate.frontend_gone();
        assert_eq!(gate.offer("goLibrary"), None);
        assert_eq!(gate.frontend_ready(), Some("goLibrary"));
    }
}
