//! Mascot engine for Shimeji-Asuna: XML parser, expression evaluator, sprite cache,
//! 2D physics, `Affordance` sync (`PlayGame` + TV), and all 8 custom behaviors.

pub mod behaviors;
pub mod environment;
pub mod error;
pub mod expr;
pub mod mascot;
pub mod sprites;
pub mod xml;

pub use behaviors::{
    BehaviorEvent, CagePhase, CagedState, CursorInteractionState, CursorMode, CursorPhase,
    CustomBehavior, CustomBehaviorStep, EatAnticipatePhase, EatAnticipateState, EatFileState,
    HoldStickyNoteState, MoodSpriteState, StickyNotePhase, WeatherSpriteState, WindowNudgePhase,
    WindowNudgeState, WindowNudgeTarget,
};
pub use environment::{ActiveWindowEnv, CursorEnv, EnvironmentState};
pub use error::EngineError;
pub use expr::{
    eval_bool, eval_condition, eval_expr, eval_number, EvalContext, ExprValue, MascotEvalView,
};
pub use mascot::{
    BehaviorPolicy, EngineEvent, EngineStats, Mascot, MascotId, MascotManager, MascotStatSnapshot,
};
pub use sprites::{
    create_image_pair, find_numbered_sprite_files, flip_horizontal_bgra, load_numbered_sprites,
    load_sprite_sheet_grid, premultiply_rgba_to_bgra, scale_rgba_and_anchor, slice_grid, ImagePair,
    MascotFrame, SpriteCache, ALPHA_CUTOFF,
};
pub use xml::{
    ActionDef, ActionNode, ActionType, AnimationDef, BehaviorDef, BehaviorRefDef, BorderType,
    MascotConfig, NextBehaviorListDef, PoseDef,
};
