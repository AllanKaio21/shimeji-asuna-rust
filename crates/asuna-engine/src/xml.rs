//! Parser for Shimeji-ee `actions.xml` and `behaviors.xml` files.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use asuna_core::Point;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::error::EngineError;

/// Border surface type an action clings to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BorderType {
    #[default]
    None,
    Floor,
    Wall,
    Ceiling,
}

impl BorderType {
    fn from_attr(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "floor" => Self::Floor,
            "wall" => Self::Wall,
            "ceiling" => Self::Ceiling,
            _ => Self::None,
        }
    }
}

/// Execution kind of an `<Action>` element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActionType {
    #[default]
    Stay,
    Move,
    Animate,
    Embedded,
    Sequence,
    Select,
}

impl ActionType {
    fn from_attr(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stay" => Self::Stay,
            "move" => Self::Move,
            "animate" => Self::Animate,
            "embedded" => Self::Embedded,
            "sequence" => Self::Sequence,
            "select" => Self::Select,
            _ => Self::Stay,
        }
    }
}

/// Single animation frame definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoseDef {
    pub image: String,
    pub image_anchor: Point,
    pub velocity: Point,
    pub duration: i32,
}

/// Conditional animation block containing one or more poses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationDef {
    pub condition: Option<String>,
    pub poses: Vec<PoseDef>,
}

/// Child node inside a `Sequence` or `Select` action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionNode {
    Inline(ActionDef),
    Reference {
        name: String,
        attrs: HashMap<String, String>,
    },
}

/// Parsed `<Action>` definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDef {
    pub name: Option<String>,
    pub action_type: ActionType,
    pub class_name: Option<String>,
    pub border_type: BorderType,
    pub loop_action: bool,
    pub draggable: bool,
    pub condition: Option<String>,
    pub affordance: Option<String>,
    pub attrs: HashMap<String, String>,
    pub animations: Vec<AnimationDef>,
    pub children: Vec<ActionNode>,
}

/// Reference inside `<NextBehaviorList>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviorRefDef {
    pub name: String,
    pub frequency: i32,
    pub condition: Option<String>,
}

/// Optional follow-up behavior selection rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextBehaviorListDef {
    pub add: bool,
    pub refs: Vec<BehaviorRefDef>,
}

/// Parsed `<Behavior>` entry from `behaviors.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviorDef {
    pub name: String,
    pub action_name: String,
    pub frequency: i32,
    pub hidden: bool,
    pub condition: Option<String>,
    pub next_behaviors: Option<NextBehaviorListDef>,
}

/// Complete parsed mascot configuration combining `actions.xml` and `behaviors.xml`.
#[derive(Debug, Clone, Default)]
pub struct MascotConfig {
    pub actions: HashMap<String, ActionDef>,
    pub behaviors: Vec<BehaviorDef>,
    pub behavior_index: HashMap<String, usize>,
}

impl MascotConfig {
    /// Loads `actions.xml` and `behaviors.xml` from `conf_dir` (e.g. `img/Asuna/conf`).
    pub fn load_from_dir(conf_dir: &Path) -> Result<Self, EngineError> {
        let actions_path = conf_dir.join("actions.xml");
        let behaviors_path = conf_dir.join("behaviors.xml");
        let actions_xml = fs::read_to_string(&actions_path)?;
        let behaviors_xml = fs::read_to_string(&behaviors_path)?;
        Self::parse(&actions_xml, &behaviors_xml)
    }

    /// Parses raw XML contents of `actions.xml` and `behaviors.xml`.
    pub fn parse(actions_xml: &str, behaviors_xml: &str) -> Result<Self, EngineError> {
        let actions = parse_actions_xml(actions_xml)?;
        let behaviors = parse_behaviors_xml(behaviors_xml)?;
        let mut behavior_index = HashMap::with_capacity(behaviors.len());
        for (idx, beh) in behaviors.iter().enumerate() {
            behavior_index.insert(beh.name.clone(), idx);
        }
        Ok(Self {
            actions,
            behaviors,
            behavior_index,
        })
    }

    /// Looks up an action definition by name.
    pub fn get_action(&self, name: &str) -> Option<&ActionDef> {
        self.actions.get(name)
    }

    /// Looks up a behavior definition by name.
    pub fn get_behavior(&self, name: &str) -> Option<&BehaviorDef> {
        let &idx = self.behavior_index.get(name)?;
        self.behaviors.get(idx)
    }

    /// Returns the set of all configured behavior names.
    pub fn behavior_names(&self) -> HashSet<String> {
        self.behaviors.iter().map(|b| b.name.clone()).collect()
    }

    /// Returns behavior names visible in the right-click context menu.
    pub fn visible_menu_behaviors(&self) -> Vec<&str> {
        self.behaviors
            .iter()
            .filter(|b| !b.hidden)
            .map(|b| b.name.as_str())
            .collect()
    }
}

fn read_attrs(e: &BytesStart<'_>) -> Result<HashMap<String, String>, EngineError> {
    let mut map = HashMap::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|err| EngineError::Xml(err.to_string()))?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let val = attr
            .unescape_value()
            .map_err(|err| EngineError::Xml(err.to_string()))?
            .into_owned();
        map.insert(key, val);
    }
    Ok(map)
}

fn parse_point_pair(raw: &str, default: Point) -> Point {
    let Some((x_s, y_s)) = raw.split_once(',') else {
        return default;
    };
    let x = x_s.trim().parse::<i32>().unwrap_or(default.x);
    let y = y_s.trim().parse::<i32>().unwrap_or(default.y);
    Point::new(x, y)
}

fn build_action_from_attrs(attrs: HashMap<String, String>) -> ActionDef {
    let name = attrs.get("Name").cloned();
    let action_type = attrs
        .get("Type")
        .map(|s| ActionType::from_attr(s))
        .unwrap_or(ActionType::Stay);
    let class_name = attrs.get("Class").cloned();
    let border_type = attrs
        .get("BorderType")
        .map(|s| BorderType::from_attr(s))
        .unwrap_or(BorderType::None);
    let loop_action = attrs
        .get("Loop")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let draggable = attrs
        .get("Draggable")
        .map(|s| !s.eq_ignore_ascii_case("false"))
        .unwrap_or(true);
    let condition = attrs.get("Condition").cloned();
    let affordance = attrs.get("Affordance").cloned();

    ActionDef {
        name,
        action_type,
        class_name,
        border_type,
        loop_action,
        draggable,
        condition,
        affordance,
        attrs,
        animations: Vec::new(),
        children: Vec::new(),
    }
}

fn build_pose_from_attrs(attrs: &HashMap<String, String>) -> PoseDef {
    let image = attrs.get("Image").cloned().unwrap_or_default();
    let image_anchor = attrs
        .get("ImageAnchor")
        .map(|s| parse_point_pair(s, Point::new(64, 128)))
        .unwrap_or_else(|| Point::new(64, 128));
    let velocity = attrs
        .get("Velocity")
        .map(|s| parse_point_pair(s, Point::new(0, 0)))
        .unwrap_or_else(|| Point::new(0, 0));
    let duration = attrs
        .get("Duration")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(1)
        .max(1);
    PoseDef {
        image,
        image_anchor,
        velocity,
        duration,
    }
}

fn local_name(bytes: &[u8]) -> String {
    let full = String::from_utf8_lossy(bytes);
    match full.rsplit_once(':') {
        Some((_, local)) => local.to_string(),
        None => full.into_owned(),
    }
}

fn parse_actions_xml(xml: &str) -> Result<HashMap<String, ActionDef>, EngineError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut actions = HashMap::new();
    let mut action_stack: Vec<ActionDef> = Vec::new();
    let mut current_anim: Option<AnimationDef> = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = local_name(e.name().as_ref());
                let attrs = read_attrs(&e)?;
                match tag.as_str() {
                    "Action" => {
                        action_stack.push(build_action_from_attrs(attrs));
                    }
                    "Animation" => {
                        current_anim = Some(AnimationDef {
                            condition: attrs.get("Condition").cloned(),
                            poses: Vec::new(),
                        });
                    }
                    "Pose" => {
                        if let Some(anim) = current_anim.as_mut() {
                            anim.poses.push(build_pose_from_attrs(&attrs));
                        }
                    }
                    "ActionReference" => {
                        if let (Some(parent), Some(name)) =
                            (action_stack.last_mut(), attrs.get("Name").cloned())
                        {
                            parent.children.push(ActionNode::Reference { name, attrs });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = local_name(e.name().as_ref());
                let attrs = read_attrs(&e)?;
                match tag.as_str() {
                    "Action" => {
                        let def = build_action_from_attrs(attrs);
                        finish_action(def, &mut action_stack, &mut actions);
                    }
                    "Animation" => {
                        if let Some(parent) = action_stack.last_mut() {
                            parent.animations.push(AnimationDef {
                                condition: attrs.get("Condition").cloned(),
                                poses: Vec::new(),
                            });
                        }
                    }
                    "Pose" => {
                        if let Some(anim) = current_anim.as_mut() {
                            anim.poses.push(build_pose_from_attrs(&attrs));
                        }
                    }
                    "ActionReference" => {
                        if let (Some(parent), Some(name)) =
                            (action_stack.last_mut(), attrs.get("Name").cloned())
                        {
                            parent.children.push(ActionNode::Reference { name, attrs });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let tag = local_name(e.name().as_ref());
                match tag.as_str() {
                    "Animation" => {
                        if let (Some(anim), Some(parent)) =
                            (current_anim.take(), action_stack.last_mut())
                        {
                            parent.animations.push(anim);
                        }
                    }
                    "Action" => {
                        if let Some(def) = action_stack.pop() {
                            finish_action(def, &mut action_stack, &mut actions);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(EngineError::Xml(err.to_string())),
            _ => {}
        }
        buf.clear();
    }

    Ok(actions)
}

fn finish_action(
    def: ActionDef,
    stack: &mut [ActionDef],
    actions: &mut HashMap<String, ActionDef>,
) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(ActionNode::Inline(def));
    } else if let Some(ref name) = def.name {
        actions.insert(name.clone(), def);
    }
}

fn strip_expr_wrapper(raw: &str) -> &str {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("#{").or_else(|| s.strip_prefix("${")) {
        if let Some(inner) = rest.strip_suffix('}') {
            return inner.trim();
        }
    }
    s
}

fn combine_conditions(outer: &[String], inner: Option<&str>) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for cond in outer {
        let stripped = strip_expr_wrapper(cond);
        if !stripped.is_empty() {
            parts.push(stripped);
        }
    }
    if let Some(c) = inner {
        let stripped = strip_expr_wrapper(c);
        if !stripped.is_empty() {
            parts.push(stripped);
        }
    }
    if parts.is_empty() {
        None
    } else if parts.len() == 1 {
        Some(format!("#{{{}}}", parts[0]))
    } else {
        let joined = parts
            .into_iter()
            .map(|p| format!("({p})"))
            .collect::<Vec<_>>()
            .join(" && ");
        Some(format!("#{{{joined}}}"))
    }
}

fn build_behavior_from_attrs(
    attrs: &HashMap<String, String>,
    condition_stack: &[String],
) -> Option<BehaviorDef> {
    let name = attrs.get("Name")?.clone();
    let action_name = attrs.get("Action").cloned().unwrap_or_else(|| name.clone());
    let frequency = attrs
        .get("Frequency")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0);
    let hidden = attrs
        .get("Hidden")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let condition = combine_conditions(condition_stack, attrs.get("Condition").map(String::as_str));

    Some(BehaviorDef {
        name,
        action_name,
        frequency,
        hidden,
        condition,
        next_behaviors: None,
    })
}

fn build_behavior_ref(attrs: &HashMap<String, String>) -> Option<BehaviorRefDef> {
    let name = attrs.get("Name")?.clone();
    let frequency = attrs
        .get("Frequency")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(1);
    let condition = attrs.get("Condition").cloned();
    Some(BehaviorRefDef {
        name,
        frequency,
        condition,
    })
}

fn parse_behaviors_xml(xml: &str) -> Result<Vec<BehaviorDef>, EngineError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut behaviors = Vec::new();
    let mut condition_stack: Vec<String> = Vec::new();
    let mut current_behavior: Option<BehaviorDef> = None;
    let mut current_next_list: Option<NextBehaviorListDef> = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = local_name(e.name().as_ref());
                let attrs = read_attrs(&e)?;
                match tag.as_str() {
                    "Condition" => {
                        condition_stack.push(attrs.get("Condition").cloned().unwrap_or_default());
                    }
                    "Behavior" => {
                        current_behavior = build_behavior_from_attrs(&attrs, &condition_stack);
                    }
                    "NextBehaviorList" => {
                        let add = attrs
                            .get("Add")
                            .map(|s| s.eq_ignore_ascii_case("true"))
                            .unwrap_or(true);
                        current_next_list = Some(NextBehaviorListDef {
                            add,
                            refs: Vec::new(),
                        });
                    }
                    "BehaviorReference" => {
                        if let (Some(list), Some(r)) =
                            (current_next_list.as_mut(), build_behavior_ref(&attrs))
                        {
                            list.refs.push(r);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = local_name(e.name().as_ref());
                let attrs = read_attrs(&e)?;
                match tag.as_str() {
                    "Behavior" => {
                        if let Some(beh) = build_behavior_from_attrs(&attrs, &condition_stack) {
                            behaviors.push(beh);
                        }
                    }
                    "BehaviorReference" => {
                        if let (Some(list), Some(r)) =
                            (current_next_list.as_mut(), build_behavior_ref(&attrs))
                        {
                            list.refs.push(r);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let tag = local_name(e.name().as_ref());
                match tag.as_str() {
                    "Condition" => {
                        condition_stack.pop();
                    }
                    "NextBehaviorList" => {
                        if let (Some(list), Some(beh)) =
                            (current_next_list.take(), current_behavior.as_mut())
                        {
                            beh.next_behaviors = Some(list);
                        }
                    }
                    "Behavior" => {
                        if let Some(beh) = current_behavior.take() {
                            behaviors.push(beh);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(EngineError::Xml(err.to_string())),
            _ => {}
        }
        buf.clear();
    }

    Ok(behaviors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asuna_conf_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("img")
            .join("Asuna")
            .join("conf")
    }

    #[test]
    fn parses_real_asuna_actions_and_behaviors_xml() {
        let cfg = MascotConfig::load_from_dir(&asuna_conf_dir()).expect("valid Asuna XML");
        assert!(
            cfg.actions.len() >= 30,
            "expected >=30 actions, got {}",
            cfg.actions.len()
        );
        assert!(
            cfg.behaviors.len() >= 25,
            "expected >=25 behaviors, got {}",
            cfg.behaviors.len()
        );

        for required_action in [
            "Stand",
            "Walk",
            "Falling",
            "Pinched",
            "PlayGame",
            "PlayGameTV",
            "PlayGameDestroy",
            "Mysterious Shadow",
            "PullUpShimeji",
        ] {
            assert!(
                cfg.get_action(required_action).is_some(),
                "missing action: {required_action}"
            );
        }

        for required_behavior in [
            "Fall",
            "Dragged",
            "Thrown",
            "StandUp",
            "SitDown",
            "PlayGame",
            "Eat Pudding",
            "Sleep",
        ] {
            assert!(
                cfg.get_behavior(required_behavior).is_some(),
                "missing behavior: {required_behavior}"
            );
        }

        let play_game = cfg.get_behavior("PlayGame").unwrap();
        let play_cond = play_game.condition.as_deref().unwrap_or("");
        assert!(
            play_cond.contains("floor.isOn"),
            "missing inherited floor condition: {play_cond}"
        );
        assert!(
            play_cond.contains("PlayGameActive"),
            "missing inner PlayGame condition: {play_cond}"
        );

        let walk = cfg.get_behavior("WalkAlongWorkAreaFloor").unwrap();
        assert!(walk
            .condition
            .as_deref()
            .unwrap_or("")
            .contains("floor.isOn"));

        let visible = cfg.visible_menu_behaviors();
        assert!(visible.contains(&"PlayGame"));
        assert!(!visible.contains(&"Fall"));
    }
}
