//! Unified UI command enum, localized context-menu model, and native Win32 popup menu fallback.

use std::path::PathBuf;

use asuna_core::{AiMessages, AllowedFlag, Point, ShimejiSettings};
use asuna_engine::MascotId;

/// Commands sent from native Windows UI widgets (layered windows, tray, menu, OLE DnD) to the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    SpawnAnother,
    FollowCursor,
    ReduceToOne,
    RestoreWindows,
    OpenStats,
    OpenSettings,
    OpenTrayPanel(Point),
    TogglePause,
    ToggleAllowed(AllowedFlag),
    RestoreAllowedDefaults,
    SetLanguage(String),
    SetBehavior {
        mascot_id: Option<MascotId>,
        name: String,
    },
    EvaluateLol,
    PromptStickyNote,
    DismissStickyNote,
    ToggleCage,
    ReconnectOllama,
    DismissMascot(MascotId),
    DismissOthers(MascotId),
    DismissAllOthers(MascotId),
    Exit,
    DragStart {
        mascot_id: MascotId,
        cursor: Point,
    },
    DragMove {
        mascot_id: MascotId,
        cursor: Point,
    },
    DragEnd {
        mascot_id: MascotId,
    },
    MiddleClickMascot(MascotId),
    BubbleClicked,
    StickyNoteClicked(Point),
    StickyNoteDismissClicked,
    FilesDragEnter,
    FilesDragLeave,
    FilesDropped(Vec<PathBuf>),
    TextDropped(String),
    TrayMenuRequested(Point),
    MascotMenuRequested {
        mascot_id: MascotId,
        cursor: Point,
    },
}

/// Tree representation of the localized context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    Item {
        id: u32,
        label: String,
        checked: Option<bool>,
        command: UiCommand,
    },
    Submenu {
        label: String,
        items: Vec<MenuEntry>,
    },
    Separator,
}

/// Built context-menu hierarchy with ID-to-command lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuModel {
    pub entries: Vec<MenuEntry>,
}

impl MenuModel {
    /// Looks up the [`UiCommand`] associated with a Win32 menu item ID.
    pub fn find_command(&self, target_id: u32) -> Option<UiCommand> {
        find_in_entries(&self.entries, target_id)
    }

    /// Sets the checkmark state for every entry matching `target`.
    pub fn set_command_checked(&mut self, target: &UiCommand, is_checked: bool) {
        set_checked_in_entries(&mut self.entries, target, is_checked);
    }
}

fn set_checked_in_entries(entries: &mut [MenuEntry], target: &UiCommand, is_checked: bool) {
    for entry in entries {
        match entry {
            MenuEntry::Item {
                command, checked, ..
            } if command == target => {
                *checked = Some(is_checked);
            }
            MenuEntry::Submenu { items, .. } => {
                set_checked_in_entries(items, target, is_checked);
            }
            _ => {}
        }
    }
}

fn find_in_entries(entries: &[MenuEntry], target_id: u32) -> Option<UiCommand> {
    for entry in entries {
        match entry {
            MenuEntry::Item { id, command, .. } if *id == target_id => {
                return Some(command.clone());
            }
            MenuEntry::Submenu { items, .. } => {
                if let Some(cmd) = find_in_entries(items, target_id) {
                    return Some(cmd);
                }
            }
            _ => {}
        }
    }
    None
}

/// Builds the complete localized Shimeji-Asuna context menu (Java parity + AI & Rust Studio).
pub fn build_context_menu(
    messages: &AiMessages,
    visible_behaviors: &[&str],
    settings: &ShimejiSettings,
    is_paused: bool,
    is_caged: bool,
    has_sticky_note: bool,
    mascot_id: Option<MascotId>,
) -> MenuModel {
    let mut next_id = 1001u32;
    let mut alloc = || {
        let id = next_id;
        next_id += 1;
        id
    };

    let mut entries = vec![
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("CallAnother", "Call another"),
            checked: None,
            command: UiCommand::SpawnAnother,
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("FollowCursor", "Follow cursor"),
            checked: None,
            command: UiCommand::FollowCursor,
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("RestoreWindows", "Restore windows"),
            checked: None,
            command: UiCommand::RestoreWindows,
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("RevealStatistics", "Reveal statistics"),
            checked: None,
            command: UiCommand::OpenStats,
        },
    ];

    if !visible_behaviors.is_empty() {
        let sub_items = visible_behaviors
            .iter()
            .map(|&name| {
                let disabled = settings.disabled_behaviors.contains(name);
                MenuEntry::Item {
                    id: alloc(),
                    label: messages.get(name, name),
                    checked: Some(!disabled),
                    command: UiCommand::SetBehavior {
                        mascot_id,
                        name: name.to_string(),
                    },
                }
            })
            .collect();
        entries.push(MenuEntry::Submenu {
            label: messages.get("SetBehaviour", "Set behaviour"),
            items: sub_items,
        });
    }

    // Allowed behaviours submenu with live checkmarks
    let allowed_items = vec![
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("BreedingCloning", "Breeding/Cloning"),
            checked: Some(settings.breeding),
            command: UiCommand::ToggleAllowed(AllowedFlag::Breeding),
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("BreedingTransient", "Transients"),
            checked: Some(settings.transients),
            command: UiCommand::ToggleAllowed(AllowedFlag::Transients),
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("Transformation", "Transformation"),
            checked: Some(settings.transformation),
            command: UiCommand::ToggleAllowed(AllowedFlag::Transformation),
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("ThrowingWindows", "Throwing windows"),
            checked: Some(settings.throwing),
            command: UiCommand::ToggleAllowed(AllowedFlag::Throwing),
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("SoundEffects", "Sound effects"),
            checked: Some(settings.sounds),
            command: UiCommand::ToggleAllowed(AllowedFlag::Sounds),
        },
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("Multiscreen", "Multiscreen"),
            checked: Some(settings.multiscreen),
            command: UiCommand::ToggleAllowed(AllowedFlag::Multiscreen),
        },
        MenuEntry::Separator,
        MenuEntry::Item {
            id: alloc(),
            label: messages.get("Reset", "Restore defaults"),
            checked: None,
            command: UiCommand::RestoreAllowedDefaults,
        },
    ];
    entries.push(MenuEntry::Submenu {
        label: messages.get("AllowedBehaviours", "Allowed behaviours"),
        items: allowed_items,
    });

    entries.push(MenuEntry::Separator);

    entries.push(MenuEntry::Item {
        id: alloc(),
        label: if is_paused {
            messages.get("ResumeAnimations", "Resume animations")
        } else {
            messages.get("PauseAnimations", "Pause animations")
        },
        checked: Some(is_paused),
        command: UiCommand::TogglePause,
    });

    entries.push(MenuEntry::Separator);

    if let Some(id) = mascot_id {
        entries.push(MenuEntry::Item {
            id: alloc(),
            label: messages.get("Dismiss", "Dismiss"),
            checked: None,
            command: UiCommand::DismissMascot(id),
        });
        entries.push(MenuEntry::Item {
            id: alloc(),
            label: messages.get("DismissOthers", "Dismiss others"),
            checked: None,
            command: UiCommand::DismissOthers(id),
        });
        entries.push(MenuEntry::Item {
            id: alloc(),
            label: messages.get("DismissAllOthers", "Dismiss all others"),
            checked: None,
            command: UiCommand::DismissAllOthers(id),
        });
    }
    entries.push(MenuEntry::Item {
        id: alloc(),
        label: messages.get("DismissAll", "Dismiss all"),
        checked: None,
        command: UiCommand::Exit,
    });

    entries.push(MenuEntry::Separator);

    entries.push(MenuEntry::Item {
        id: alloc(),
        label: messages.get("AiMenuEvaluateLol", "AI: Evaluate (LoL)"),
        checked: None,
        command: UiCommand::EvaluateLol,
    });
    entries.push(MenuEntry::Item {
        id: alloc(),
        label: messages.get("AiMenuHoldStickyNote", "Hold Sticky Note"),
        checked: None,
        command: UiCommand::PromptStickyNote,
    });
    if has_sticky_note {
        entries.push(MenuEntry::Item {
            id: alloc(),
            label: messages.get("AiMenuDismissStickyNote", "Dismiss Sticky Note"),
            checked: None,
            command: UiCommand::DismissStickyNote,
        });
    }
    entries.push(MenuEntry::Item {
        id: alloc(),
        label: if is_caged {
            messages.get("AiMenuReleaseFromCage", "Release from Cage")
        } else {
            messages.get("AiMenuTrapInCage", "Trap in Cage")
        },
        checked: None,
        command: UiCommand::ToggleCage,
    });
    entries.push(MenuEntry::Item {
        id: alloc(),
        label: messages.get("AiMenuReconnectOllama", "AI: Reconnect Ollama"),
        checked: None,
        command: UiCommand::ReconnectOllama,
    });

    entries.push(MenuEntry::Separator);

    entries.push(MenuEntry::Item {
        id: alloc(),
        label: messages.get("Settings", "Settings"),
        checked: None,
        command: UiCommand::OpenSettings,
    });

    MenuModel { entries }
}

/// Displays a native Win32 popup menu fallback at `screen_pos` and returns the chosen command.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn track_popup_menu(
    hwnd_raw: isize,
    screen_pos: Point,
    model: &MenuModel,
) -> Option<UiCommand> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, PostMessageW, SetForegroundWindow,
        TrackPopupMenuEx, HMENU, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
    };

    fn populate(hmenu: HMENU, entries: &[MenuEntry]) {
        for entry in entries {
            match entry {
                MenuEntry::Separator => {
                    let _ = unsafe { AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null()) };
                }
                MenuEntry::Item {
                    id, label, checked, ..
                } => {
                    let mut flags = MF_STRING;
                    if let Some(c) = checked {
                        flags |= if *c { MF_CHECKED } else { MF_UNCHECKED };
                    }
                    let mut wide: Vec<u16> = label.encode_utf16().collect();
                    wide.push(0);
                    let _ =
                        unsafe { AppendMenuW(hmenu, flags, *id as usize, PCWSTR(wide.as_ptr())) };
                }
                MenuEntry::Submenu { label, items } => {
                    if let Ok(sub) = unsafe { CreatePopupMenu() } {
                        populate(sub, items);
                        let mut wide: Vec<u16> = label.encode_utf16().collect();
                        wide.push(0);
                        let _ = unsafe {
                            AppendMenuW(hmenu, MF_POPUP, sub.0 as usize, PCWSTR(wide.as_ptr()))
                        };
                    }
                }
            }
        }
    }

    let hmenu = unsafe { CreatePopupMenu() }.ok()?;
    populate(hmenu, &model.entries);

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let cmd_id = unsafe {
        TrackPopupMenuEx(
            hmenu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            screen_pos.x,
            screen_pos.y,
            hwnd,
            None,
        )
    };
    let _ = unsafe { DestroyMenu(hmenu) };
    let _ = unsafe { PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0)) };

    if cmd_id.0 > 0 {
        model.find_command(cmd_id.0 as u32)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn track_popup_menu(
    _hwnd_raw: isize,
    _screen_pos: Point,
    _model: &MenuModel,
) -> Option<UiCommand> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_includes_allowed_flags_settings_and_targets_mascot() {
        let msgs = AiMessages::default();
        let behaviors = ["StandUp", "PlayGame"];
        let settings = ShimejiSettings {
            breeding: false,
            ..ShimejiSettings::default()
        };

        let uncaged = build_context_menu(
            &msgs,
            &behaviors,
            &settings,
            false,
            false,
            false,
            Some(MascotId(1)),
        );
        assert!(uncaged
            .entries
            .iter()
            .any(|e| matches!(e, MenuEntry::Item { label, .. } if label == "Trap in Cage")));
        assert!(uncaged.entries.iter().any(|e| matches!(
            e,
            MenuEntry::Item {
                command: UiCommand::OpenSettings,
                ..
            }
        )));
        assert!(uncaged.entries.iter().any(|e| matches!(
            e,
            MenuEntry::Item {
                command: UiCommand::RestoreWindows,
                ..
            }
        )));

        // Allowed submenu has Breeding unchecked
        let allowed_sub = uncaged.entries.iter().find_map(|e| match e {
            MenuEntry::Submenu { label, items } if label == "Allowed behaviours" => Some(items),
            _ => None,
        });
        let breeding_checked = allowed_sub.and_then(|items| {
            items.iter().find_map(|e| match e {
                MenuEntry::Item {
                    command: UiCommand::ToggleAllowed(AllowedFlag::Breeding),
                    checked,
                    ..
                } => *checked,
                _ => None,
            })
        });
        assert_eq!(breeding_checked, Some(false));

        let caged = build_context_menu(&msgs, &behaviors, &settings, true, true, true, None);
        assert!(caged.entries.iter().any(|e| matches!(
            e,
            MenuEntry::Item {
                command: UiCommand::DismissStickyNote,
                ..
            }
        )));
        assert!(caged
            .entries
            .iter()
            .any(|e| matches!(e, MenuEntry::Item { label, .. } if label == "Release from Cage")));
        assert!(caged
            .entries
            .iter()
            .any(|e| matches!(e, MenuEntry::Item { label, .. } if label == "Resume animations")));

        let mut found_play_targeted = false;
        for id in 1000..1060 {
            if uncaged.find_command(id)
                == Some(UiCommand::SetBehavior {
                    mascot_id: Some(MascotId(1)),
                    name: "PlayGame".into(),
                })
            {
                found_play_targeted = true;
            }
        }
        assert!(found_play_targeted);
    }
}
