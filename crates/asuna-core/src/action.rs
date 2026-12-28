//! AI action commands and fault-tolerant `ACTION|PHRASE` reply parser.
//!
//! Mirrors `ShimejiAiBridge.AiAction`, `ParsedReply`, and `parseActionAndText`.

use unicode_normalization::UnicodeNormalization;

use crate::i18n::AiMessages;

/// Maximum speech bubble text length returned by the parser.
pub const MAX_REPLY_CHARS: usize = 140;

/// Behaviors that must not be interrupted by background AI reactions.
pub const UNINTERRUPTABLE_BEHAVIORS: &[&str] = &[
    "Dragged",
    "Fall",
    "Thrown",
    "PlayGame",
    "PlayGameTV",
    "PlayGameDestroy",
    "PullUp",
    "Divided",
];

/// Default system prompt sent to AI providers.
pub const DEFAULT_SYSTEM_PROMPT: &str = "\
You are Asuna, a cute and slightly sarcastic chibi. \
Reply using the exact format ACTION|PHRASE (1 short sentence, max 20 words). \
Actions: WAVE, SIT, DANGLE, JUMP, SLEEP, WALK, RUN, PUDDING, EAT, PLAY, DANCE, ENJOY.\n\
Ex1: App opened: Spotify | Style: short joke -> DANGLE|Spotify open? Coding just became a music video!\n\
Ex2: App opened: VS Code | Style: interesting fun fact -> WAVE|Did you know VS Code is built with TypeScript and Electron?\n\
Ex3: Game: LoL | Build Review | Champion: Yasuo | Tip: build anti-heal and magic resist against Lux -> SIT|Lux and enemy healing hurt! Grab anti-heal and MR soon.\n\
Ex4: Event: Music playing | Artist: Linkin Park | Track: Numb -> DANCE|Classic track! Time to jam!\n\
Ex5: Event: Ate trash file | Name: old.tmp | Count: 1 -> EAT|Chomp! Sent old.tmp straight to the Recycle Bin!\n\
Ex6: Dev Event: git_commit | Repo: my-app | Status: success | Msg: fix login -> JUMP|Nice! Fresh commit in my-app!";

/// 1:1 mapping from AI commands to behavior names in `img/Asuna/conf/behaviors.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiAction {
    Wave,
    Stand,
    Sit,
    Dangle,
    Sleep,
    Jump,
    Walk,
    Run,
    Pudding,
    Eat,
    Play,
    Dance,
    Enjoy,
    NudgeWindow,
    HoldStickyNote,
    Dizzy,
    PushCursor,
    Cage,
}

impl AiAction {
    /// Returns the matching behavior name in `behaviors.xml`.
    pub fn behavior_name(self) -> &'static str {
        match self {
            Self::Wave
            | Self::Stand
            | Self::NudgeWindow
            | Self::HoldStickyNote
            | Self::PushCursor => "StandUp",
            Self::Sit | Self::Dizzy | Self::Cage => "SitDown",
            Self::Dangle | Self::Dance | Self::Enjoy => "SitWhileDanglingLegs",
            Self::Sleep => "Sleep",
            Self::Jump => "Jump",
            Self::Walk => "WalkAlongWorkAreaFloor",
            Self::Run => "RunAlongWorkAreaFloor",
            Self::Pudding | Self::Eat => "Eat Pudding",
            Self::Play => "PlayGame",
        }
    }

    /// Parses a normalized command token (supporting PT-BR aliases), defaulting to [`Self::Wave`].
    pub fn from_command(raw: &str) -> Self {
        Self::parse_exact(&normalize_command(raw)).unwrap_or(Self::Wave)
    }

    fn parse_exact(norm: &str) -> Option<Self> {
        match norm {
            "WAVE" => Some(Self::Wave),
            "STAND" => Some(Self::Stand),
            "SIT" => Some(Self::Sit),
            "DANGLE" => Some(Self::Dangle),
            "SLEEP" => Some(Self::Sleep),
            "JUMP" => Some(Self::Jump),
            "WALK" => Some(Self::Walk),
            "RUN" => Some(Self::Run),
            "PUDDING" => Some(Self::Pudding),
            "EAT" => Some(Self::Eat),
            "PLAY" => Some(Self::Play),
            "DANCE" => Some(Self::Dance),
            "ENJOY" => Some(Self::Enjoy),
            "NUDGEWINDOW" => Some(Self::NudgeWindow),
            "HOLDSTICKYNOTE" => Some(Self::HoldStickyNote),
            "DIZZY" | "TONTA" => Some(Self::Dizzy),
            "PUSHCURSOR" | "EMPURRARCURSOR" => Some(Self::PushCursor),
            "CAGE" | "GAIOLA" => Some(Self::Cage),
            _ => None,
        }
    }
}

/// Parsed output from an LLM reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReply {
    pub action: AiAction,
    pub text: String,
    pub valid_format: bool,
}

/// Normalizes a command string: NFD decomposition, strips accents/non-letters, uppercases ASCII.
pub fn normalize_command(raw: &str) -> String {
    raw.trim()
        .nfd()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Fault-tolerant parser for the `ACTION|PHRASE` format.
pub fn parse_action_and_text(raw: Option<&str>, messages: &AiMessages) -> ParsedReply {
    let Some(raw_text) = raw.filter(|s| !s.trim().is_empty()) else {
        return ParsedReply {
            action: AiAction::Wave,
            text: messages.get("AiDefaultSpeech", "I am right here watching you~"),
            valid_format: false,
        };
    };

    let without_think = strip_think_tags(raw_text);
    let single = without_think
        .replace(['\r', '\n'], " ")
        .replace('`', "")
        .replace("**", "");
    let single = single.trim();

    let (has_pipe, action_part, mut text_part) = match single.split_once('|') {
        Some((a, t)) => (true, a.trim(), t.trim().to_string()),
        None => (false, "", single.to_string()),
    };

    if text_part.chars().count() >= 2
        && ((text_part.starts_with('"') && text_part.ends_with('"'))
            || (text_part.starts_with('\'') && text_part.ends_with('\'')))
    {
        let mut chars = text_part.chars();
        chars.next();
        chars.next_back();
        text_part = chars.as_str().trim().to_string();
    }

    text_part = truncate_reply(&text_part, MAX_REPLY_CHARS);

    if text_part.is_empty() {
        text_part = messages.get(
            "AiDefaultSpeechWatching",
            "Keeping an eye on what you are doing~",
        );
    }

    let exact = if has_pipe {
        AiAction::parse_exact(&normalize_command(action_part))
    } else {
        None
    };

    ParsedReply {
        action: exact.unwrap_or(AiAction::Wave),
        text: text_part,
        valid_format: exact.is_some(),
    }
}

/// Removes all `<think>...</think>` blocks case-insensitively (supports multiline).
fn strip_think_tags(input: &str) -> String {
    let open = "<think>";
    let close = "</think>";
    let mut out = input.to_string();

    loop {
        let lower = out.to_ascii_lowercase();
        let Some(start) = lower.find(open) else {
            break;
        };
        let search_from = start + open.len();
        let Some(rel_end) = lower[search_from..].find(close) else {
            break;
        };
        let end = search_from + rel_end + close.len();
        out.replace_range(start..end, " ");
    }

    out
}

/// Truncates text longer than `max_chars` Unicode scalar values cleanly on a word boundary.
fn truncate_reply(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let limit = max_chars.saturating_sub(3);
    let prefix: String = text.chars().take(limit).collect();
    let cut_chars = match prefix.rfind(' ') {
        Some(byte_idx) => {
            let char_idx = prefix[..byte_idx].chars().count();
            if char_idx > 60 {
                char_idx
            } else {
                limit
            }
        }
        None => limit,
    };
    let head: String = text.chars().take(cut_chars).collect();
    format!("{}...", head.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_pipe_reply_and_strips_think_and_markdown() {
        let msgs = AiMessages::default();
        let raw = "<think>internal\nreasoning</think>\n**`jump`**|\"Hora de comemorar!\"";
        let parsed = parse_action_and_text(Some(raw), &msgs);
        assert_eq!(parsed.action, AiAction::Jump);
        assert_eq!(parsed.text, "Hora de comemorar!");
        assert!(parsed.valid_format);
    }

    #[test]
    fn supports_portuguese_aliases_and_accents() {
        let msgs = AiMessages::default();
        assert_eq!(normalize_command("dánçe!"), "DANCE");
        assert_eq!(AiAction::from_command("tonta"), AiAction::Dizzy);
        assert_eq!(
            AiAction::from_command("empurrar_cursor"),
            AiAction::PushCursor
        );
        assert_eq!(AiAction::from_command("gaiola"), AiAction::Cage);

        let parsed = parse_action_and_text(Some("gaiola|Me tira daqui!"), &msgs);
        assert_eq!(parsed.action, AiAction::Cage);
        assert_eq!(parsed.action.behavior_name(), "SitDown");
        assert!(parsed.valid_format);
    }

    #[test]
    fn handles_missing_pipe_unknown_action_and_empty_input() {
        let msgs = AiMessages::default();

        let empty = parse_action_and_text(None, &msgs);
        assert_eq!(empty.action, AiAction::Wave);
        assert!(!empty.valid_format);
        assert_eq!(empty.text, "I am right here watching you~");

        let no_pipe = parse_action_and_text(Some("Sem pipe aqui"), &msgs);
        assert_eq!(no_pipe.action, AiAction::Wave);
        assert!(!no_pipe.valid_format);
        assert_eq!(no_pipe.text, "Sem pipe aqui");

        let unknown = parse_action_and_text(Some("EXPLODE|Oops"), &msgs);
        assert_eq!(unknown.action, AiAction::Wave);
        assert!(!unknown.valid_format);
        assert_eq!(unknown.text, "Oops");

        let empty_text = parse_action_and_text(Some("SIT|   "), &msgs);
        assert_eq!(empty_text.action, AiAction::Sit);
        assert!(empty_text.valid_format);
        assert_eq!(empty_text.text, "Keeping an eye on what you are doing~");
    }

    #[test]
    fn truncates_long_utf8_replies_safely() {
        let msgs = AiMessages::default();
        let long = "Olá mundo ".repeat(25);
        let parsed = parse_action_and_text(Some(&format!("WAVE|{long}")), &msgs);
        assert!(parsed.text.ends_with("..."));
        assert!(parsed.text.chars().count() <= MAX_REPLY_CHARS);
    }
}
