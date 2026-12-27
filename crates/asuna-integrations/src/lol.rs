//! Riot Live Client Data API client and pure-Rust match/build state tracker.
//!
//! Mirrors `LolLiveClient.java` and `LolGameStateTracker.java`.

use std::collections::HashMap;
use std::time::Duration;

use asuna_core::{AiConfig, AiMessages};
use serde_json::Value;

const MISSES_TO_END_MATCH: u32 = 3;

const HEALING_CHAMPS: &[&str] = &[
    "aatrox",
    "soraka",
    "vladimir",
    "warwick",
    "dr. mundo",
    "drmundo",
    "sylas",
    "briar",
    "swain",
    "yuumi",
    "fiora",
    "irelia",
    "kayn",
    "hecarim",
    "zac",
    "samira",
    "senna",
    "nami",
    "sona",
];

const AP_THREAT_CHAMPS: &[&str] = &[
    "lux",
    "ahri",
    "syndra",
    "veigar",
    "viktor",
    "katarina",
    "akali",
    "evelynn",
    "brand",
    "fizz",
    "diana",
    "leblanc",
    "mordekaiser",
    "swain",
    "vladimir",
    "hwei",
    "zyra",
    "orianna",
    "cassiopeia",
    "anivia",
    "xerath",
    "vel'koz",
    "karma",
];

const AD_THREAT_CHAMPS: &[&str] = &[
    "yasuo",
    "yone",
    "zed",
    "jinx",
    "caitlyn",
    "jhin",
    "kai'sa",
    "kaisa",
    "vayne",
    "darius",
    "riven",
    "master yi",
    "viego",
    "kha'zix",
    "khazix",
    "draven",
    "tristana",
    "talon",
    "lucian",
    "twitch",
    "irelia",
    "fiora",
    "qiyana",
];

const TANK_CHAMPS: &[&str] = &[
    "ornn",
    "malphite",
    "sion",
    "sejuani",
    "amumu",
    "leona",
    "nautilus",
    "zac",
    "tahm kench",
    "cho'gath",
    "chogath",
    "maokai",
    "rammus",
    "shen",
    "dr. mundo",
    "drmundo",
    "k'sante",
    "ksante",
    "poppy",
    "alistar",
    "braum",
    "thresh",
];

/// Returns `true` if `url` points strictly to `127.0.0.1` or `localhost`.
pub fn is_local_host(url: &str) -> bool {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("").trim();
    host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost")
}

/// Dedicated HTTPS client for Riot's local Live Client Data API (`127.0.0.1:2999`).
pub struct LolLiveClient {
    endpoint_url: String,
    client: reqwest::Client,
}

impl LolLiveClient {
    /// Creates a client from [`AiConfig`].
    pub fn from_config(config: &AiConfig) -> Self {
        Self::new(config.lol_url.clone())
    }

    /// Creates a client accepting self-signed TLS certs **only** for loopback hosts.
    pub fn new(endpoint_url: String) -> Self {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(1500))
            .timeout(Duration::from_millis(2000));

        if is_local_host(&endpoint_url) {
            builder = builder.danger_accept_invalid_certs(true);
        }

        let client = builder.build().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            endpoint_url,
            client,
        }
    }

    /// Configured endpoint URL.
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    /// Fetches `/liveclientdata/allgamedata`, returning `None` silently outside a match.
    pub async fn fetch_all_game_data_json(&self) -> Option<String> {
        let resp = self
            .client
            .get(&self.endpoint_url)
            .header("Accept", "application/json")
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.text().await.ok()
    }
}

/// High-level League of Legends trigger emitted by [`LolGameStateTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LolEventType {
    MatchStart,
    PlayerDeath,
    Multikill,
    PlayerKill,
    PlayerAssist,
    Objective,
    TimeMilestone,
}

/// Trigger event summarized for concise AI prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LolEvent {
    pub event_type: LolEventType,
    pub champion_name: String,
    pub game_minutes: i32,
    pub kills: i32,
    pub deaths: i32,
    pub assists: i32,
    pub creep_score: i32,
    pub description: String,
    pub prompt_line: String,
}

/// Pure-Rust build and macro evaluation produced from a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildEvaluation {
    pub champion_name: String,
    pub game_minutes: i32,
    pub kills: i32,
    pub deaths: i32,
    pub assists: i32,
    pub creep_score: i32,
    pub current_gold: i32,
    pub items_summary: String,
    pub recommendation: String,
    pub prompt_line: String,
    pub offline_summary: String,
}

/// Stateful comparator for `/liveclientdata/allgamedata` snapshots.
#[derive(Debug, Clone)]
pub struct LolGameStateTracker {
    in_game: bool,
    consecutive_misses: u32,
    champion_name: String,
    player_team: String,
    kills: i32,
    deaths: i32,
    assists: i32,
    creep_score: i32,
    level: i32,
    item_count: usize,
    game_time_seconds: f64,
    last_processed_event_id: i32,
    last_milestone_minutes: i32,
}

impl Default for LolGameStateTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl LolGameStateTracker {
    /// Creates an idle tracker outside of a match.
    pub fn new() -> Self {
        Self {
            in_game: false,
            consecutive_misses: 0,
            champion_name: "Unknown".to_string(),
            player_team: String::new(),
            kills: 0,
            deaths: 0,
            assists: 0,
            creep_score: 0,
            level: 1,
            item_count: 0,
            game_time_seconds: 0.0,
            last_processed_event_id: -1,
            last_milestone_minutes: 0,
        }
    }

    pub fn is_in_game(&self) -> bool {
        self.in_game
    }

    pub fn champion_name(&self) -> &str {
        &self.champion_name
    }

    pub fn kills(&self) -> i32 {
        self.kills
    }

    pub fn deaths(&self) -> i32 {
        self.deaths
    }

    pub fn assists(&self) -> i32 {
        self.assists
    }

    pub fn creep_score(&self) -> i32 {
        self.creep_score
    }

    pub fn level(&self) -> i32 {
        self.level
    }

    pub fn item_count(&self) -> usize {
        self.item_count
    }

    pub fn game_time_seconds(&self) -> f64 {
        self.game_time_seconds
    }

    pub fn last_processed_event_id(&self) -> i32 {
        self.last_processed_event_id
    }

    /// Registers a missed poll; resets state after [`MISSES_TO_END_MATCH`] consecutive misses.
    pub fn on_poll_missed(&mut self) {
        if !self.in_game {
            return;
        }
        self.consecutive_misses += 1;
        if self.consecutive_misses >= MISSES_TO_END_MATCH {
            self.reset();
        }
    }

    /// Clears all match tracking state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Updates state from a raw `/liveclientdata/allgamedata` JSON string and returns
    /// the highest-priority new event, if any.
    pub fn update_from_json(
        &mut self,
        json: Option<&str>,
        messages: &AiMessages,
    ) -> Option<LolEvent> {
        let Some(raw) = json.filter(|s| !s.trim().is_empty()) else {
            self.on_poll_missed();
            return None;
        };
        let root: Value = serde_json::from_str(raw).ok()?;
        let root_obj = root.as_object()?;
        if root_obj.is_empty() {
            return None;
        }

        self.consecutive_misses = 0;

        let active_player = root.get("activePlayer").unwrap_or(&Value::Null);
        let game_data = root.get("gameData").unwrap_or(&Value::Null);
        let all_players = root
            .get("allPlayers")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let events = root
            .get("events")
            .and_then(|e| e.get("Events"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let new_game_time = json_f64(game_data, "gameTime", self.game_time_seconds);
        let new_level = json_i32(active_player, "level", self.level);
        let active_name = first_non_empty(&[
            json_str(active_player, "riotIdGameName"),
            json_str(active_player, "summonerName"),
            json_str(active_player, "riotId"),
        ]);
        let active_norm = strip_tag(&active_name);

        let mut player_teams: HashMap<String, String> = HashMap::new();
        let mut me: Option<&Value> = None;

        for p in all_players {
            let p_summ = json_str(p, "summonerName");
            let p_game = json_str(p, "riotIdGameName");
            let p_riot = json_str(p, "riotId");
            let p_team = json_str(p, "team");

            for key in [p_summ, p_game, p_riot] {
                if !key.is_empty() {
                    player_teams.insert(strip_tag(key), p_team.to_string());
                }
            }

            if me.is_none()
                && !active_norm.is_empty()
                && (active_norm.eq_ignore_ascii_case(&strip_tag(p_game))
                    || active_norm.eq_ignore_ascii_case(&strip_tag(p_summ))
                    || active_norm.eq_ignore_ascii_case(&strip_tag(p_riot)))
            {
                me = Some(p);
            }
        }
        if me.is_none() {
            me = all_players.first();
        }

        let mut new_champ = self.champion_name.clone();
        let mut new_team = self.player_team.clone();
        let mut new_kills = self.kills;
        let mut new_deaths = self.deaths;
        let mut new_assists = self.assists;
        let mut new_cs = self.creep_score;
        let mut new_items = self.item_count;

        if let Some(p) = me {
            let c = json_str(p, "championName");
            if !c.is_empty() {
                new_champ = c.to_string();
            }
            let t = json_str(p, "team");
            if !t.is_empty() {
                new_team = t.to_string();
            }
            let scores = p.get("scores").unwrap_or(&Value::Null);
            new_kills = json_i32(scores, "kills", self.kills);
            new_deaths = json_i32(scores, "deaths", self.deaths);
            new_assists = json_i32(scores, "assists", self.assists);
            new_cs = json_i32(scores, "creepScore", self.creep_score);
            new_items = p
                .get("items")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
        }

        let game_mins = (new_game_time / 60.0).floor() as i32;

        // First snapshot of a match or a newly restarted match
        if !self.in_game || new_game_time + 30.0 < self.game_time_seconds {
            let max_event_id = events
                .iter()
                .map(|ev| json_i32(ev, "EventID", -1))
                .max()
                .unwrap_or(-1);

            self.in_game = true;
            self.champion_name = new_champ;
            self.player_team = new_team;
            self.kills = new_kills;
            self.deaths = new_deaths;
            self.assists = new_assists;
            self.creep_score = new_cs;
            self.level = new_level;
            self.item_count = new_items;
            self.game_time_seconds = new_game_time;
            self.last_processed_event_id = max_event_id;
            self.last_milestone_minutes = if game_mins >= 10 {
                (game_mins / 5) * 5
            } else {
                0
            };

            return Some(self.make_event(
                LolEventType::MatchStart,
                game_mins,
                "Match started",
                messages,
            ));
        }

        // Scan only events newer than last_processed_event_id
        let mut max_id = self.last_processed_event_id;
        let mut player_died_event = false;
        let mut player_killed_event = false;
        let mut multikill_streak = 0;
        let mut objective_desc: Option<String> = None;

        for ev in events {
            let id = json_i32(ev, "EventID", -1);
            if id <= self.last_processed_event_id {
                continue;
            }
            if id > max_id {
                max_id = id;
            }

            let ev_name = json_str(ev, "EventName");
            let killer = strip_tag(json_str(ev, "KillerName"));
            let victim = strip_tag(json_str(ev, "VictimName"));
            let is_me_killer = !active_norm.is_empty() && active_norm.eq_ignore_ascii_case(&killer);
            let is_me_victim = !active_norm.is_empty() && active_norm.eq_ignore_ascii_case(&victim);
            let killer_team = player_teams.get(&killer).map(String::as_str).unwrap_or("");
            let is_ally = !new_team.is_empty() && new_team == killer_team;

            match ev_name {
                "ChampionKill" => {
                    if is_me_victim {
                        player_died_event = true;
                    }
                    if is_me_killer {
                        player_killed_event = true;
                    }
                }
                "Multikill" if is_me_killer => {
                    let streak = json_i32(ev, "KillStreak", 0);
                    if streak > multikill_streak {
                        multikill_streak = streak;
                    }
                }
                "DragonKill" => {
                    let d_type = json_str(ev, "DragonType");
                    let prefix = if is_ally {
                        "Team took Dragon"
                    } else {
                        "Enemy took Dragon"
                    };
                    objective_desc = Some(if d_type.is_empty() {
                        prefix.to_string()
                    } else {
                        format!("{prefix} {d_type}")
                    });
                }
                "BaronKill" => {
                    objective_desc = Some(
                        if is_ally {
                            "Team took Baron"
                        } else {
                            "Enemy took Baron"
                        }
                        .to_string(),
                    );
                }
                "HeraldKill" => {
                    objective_desc = Some(
                        if is_ally {
                            "Team took Rift Herald"
                        } else {
                            "Enemy took Rift Herald"
                        }
                        .to_string(),
                    );
                }
                "TurretKilled" => {
                    objective_desc = Some(
                        if is_ally {
                            "Team destroyed a turret"
                        } else {
                            "Team lost a turret"
                        }
                        .to_string(),
                    );
                }
                _ => {}
            }
        }

        let prev_kills = self.kills;
        let prev_deaths = self.deaths;
        let prev_assists = self.assists;

        self.champion_name = new_champ;
        self.player_team = new_team;
        self.kills = new_kills;
        self.deaths = new_deaths;
        self.assists = new_assists;
        self.creep_score = new_cs;
        self.level = new_level;
        self.item_count = new_items;
        self.game_time_seconds = new_game_time;
        self.last_processed_event_id = max_id;

        if player_died_event || new_deaths > prev_deaths {
            let desc = if new_deaths >= 2 {
                format!("Died again ({new_deaths} deaths)")
            } else if game_mins <= 4 {
                "Died very early".to_string()
            } else {
                "Just died".to_string()
            };
            return Some(self.make_event(LolEventType::PlayerDeath, game_mins, &desc, messages));
        }

        if multikill_streak >= 2 {
            let label = match multikill_streak {
                2 => "Double Kill",
                3 => "Triple Kill",
                4 => "Quadra Kill",
                _ => "Penta Kill",
            };
            let desc = format!("Scored {label}");
            return Some(self.make_event(LolEventType::Multikill, game_mins, &desc, messages));
        }

        if player_killed_event || new_kills > prev_kills {
            return Some(self.make_event(
                LolEventType::PlayerKill,
                game_mins,
                "Scored a kill",
                messages,
            ));
        }

        if let Some(desc) = objective_desc {
            return Some(self.make_event(LolEventType::Objective, game_mins, &desc, messages));
        }

        if new_assists > prev_assists {
            return Some(self.make_event(
                LolEventType::PlayerAssist,
                game_mins,
                "Got an assist",
                messages,
            ));
        }

        if game_mins >= 10 {
            let bucket = (game_mins / 5) * 5;
            if bucket > self.last_milestone_minutes {
                self.last_milestone_minutes = bucket;
                let desc = format!("{bucket}-minute mark");
                return Some(self.make_event(
                    LolEventType::TimeMilestone,
                    game_mins,
                    &desc,
                    messages,
                ));
            }
        }

        None
    }

    fn make_event(
        &self,
        event_type: LolEventType,
        game_mins: i32,
        description: &str,
        messages: &AiMessages,
    ) -> LolEvent {
        let hint = compute_recommendation_hint(
            event_type,
            game_mins,
            self.kills,
            self.deaths,
            self.assists,
            self.creep_score,
            description,
            messages,
        );
        let prompt_line = format_prompt(
            &self.champion_name,
            game_mins,
            self.kills,
            self.deaths,
            self.assists,
            self.creep_score,
            description,
            Some(&hint),
        );
        LolEvent {
            event_type,
            champion_name: self.champion_name.clone(),
            game_minutes: game_mins,
            kills: self.kills,
            deaths: self.deaths,
            assists: self.assists,
            creep_score: self.creep_score,
            description: description.to_string(),
            prompt_line,
        }
    }

    /// Evaluates the active match and item build in pure Rust.
    pub fn evaluate_match_and_build(json: &str, messages: &AiMessages) -> Option<BuildEvaluation> {
        if json.trim().is_empty() {
            return None;
        }
        let root: Value = serde_json::from_str(json).ok()?;
        let active_player = root.get("activePlayer").unwrap_or(&Value::Null);
        let game_data = root.get("gameData").unwrap_or(&Value::Null);
        let all_players = root.get("allPlayers").and_then(Value::as_array)?;

        let mins = (json_f64(game_data, "gameTime", 0.0) / 60.0).floor() as i32;
        let gold = json_i32(active_player, "currentGold", 0);
        let active_norm = strip_tag(&first_non_empty(&[
            json_str(active_player, "riotIdGameName"),
            json_str(active_player, "summonerName"),
            json_str(active_player, "riotId"),
        ]));

        let me = all_players
            .iter()
            .find(|p| {
                !active_norm.is_empty()
                    && (active_norm.eq_ignore_ascii_case(&strip_tag(json_str(p, "riotIdGameName")))
                        || active_norm
                            .eq_ignore_ascii_case(&strip_tag(json_str(p, "summonerName")))
                        || active_norm.eq_ignore_ascii_case(&strip_tag(json_str(p, "riotId"))))
            })
            .or_else(|| all_players.first())?;

        let champ_raw = json_str(me, "championName");
        let champ = if champ_raw.is_empty() {
            "Champion"
        } else {
            champ_raw
        };
        let my_team = json_str(me, "team");
        let my_scores = me.get("scores").unwrap_or(&Value::Null);
        let k = json_i32(my_scores, "kills", 0);
        let d = json_i32(my_scores, "deaths", 0);
        let a = json_i32(my_scores, "assists", 0);
        let cs = json_i32(my_scores, "creepScore", 0);

        let (items_summary, has_boots, has_anti_heal, has_pen, has_armor, has_mr) =
            inspect_items(me);

        let (healing_enemies, fed_healer, tank_enemies, fed_ap_enemy, fed_ad_enemy) =
            inspect_enemies(all_players, my_team);

        let mut tips = Vec::new();
        if gold >= 1300 {
            let gold_s = gold.to_string();
            tips.push(messages.format(
                "AiLolTipSpendGold",
                "recall and spend {0} gold on an item",
                &[&gold_s],
            ));
        }
        if mins >= 8 && !has_boots {
            tips.push(messages.get("AiLolTipBuyBoots", "buy boots for mobility"));
        }
        if !has_anti_heal && (healing_enemies >= 2 || fed_healer) {
            tips.push(messages.get("AiLolTipAntiHeal", "build anti-heal against enemy healing"));
        }
        if let Some((enemy, ek)) = fed_ap_enemy {
            if !has_mr {
                let ek_s = ek.to_string();
                tips.push(messages.format(
                    "AiLolTipBuyMr",
                    "build magic resist against {0} ({1} kills)",
                    &[&enemy, &ek_s],
                ));
            }
        } else if let Some((enemy, ek)) = fed_ad_enemy {
            if !has_armor {
                let ek_s = ek.to_string();
                tips.push(messages.format(
                    "AiLolTipBuyArmor",
                    "build armor against {0} ({1} kills)",
                    &[&enemy, &ek_s],
                ));
            }
        }
        if mins >= 15 && tank_enemies >= 2 && !has_pen {
            tips.push(messages.get("AiLolTipBuyPen", "build penetration against enemy tanks"));
        }

        let cs_per_min = if mins >= 5 {
            cs as f64 / mins as f64
        } else {
            6.0
        };
        if tips.is_empty() {
            if cs_per_min < 5.5 && mins >= 10 {
                let cs_s = cs.to_string();
                let mins_s = mins.to_string();
                tips.push(messages.format(
                    "AiLolTipImproveFarm",
                    "focus on improving your farm ({0} CS at {1}m)",
                    &[&cs_s, &mins_s],
                ));
            } else if d > k + 1 {
                tips.push(messages.get("AiLolTipPlaySafe", "play safe and ward your lane"));
            } else {
                tips.push(messages.get(
                    "AiLolTipBuildOk",
                    "build looks solid, keep river vision and contest objectives",
                ));
            }
        }

        let raw_sep = messages.get("AiLolTipJoinSeparator", " and ");
        let sep = if raw_sep.starts_with(' ') || raw_sep.ends_with(' ') {
            raw_sep
        } else {
            format!(" {} ", raw_sep.trim())
        };
        let recommendation = if tips.len() >= 2 {
            format!("{}{sep}{}", tips[0], tips[1])
        } else {
            tips[0].clone()
        };

        let prompt_line = format!(
            "Game: LoL | Build Review | Champion: {champ} | Time: {}m | KDA: {k}/{d}/{a} | CS: {cs} | Gold: {gold} | Items: {items_summary} | Tip: {recommendation} | Format: ACTION|PHRASE",
            mins.max(0)
        );
        let k_s = k.to_string();
        let d_s = d.to_string();
        let a_s = a.to_string();
        let cs_s = cs.to_string();
        let gold_s = gold.to_string();
        let offline_summary = messages.format(
            "AiLolBuildSummary",
            "{0} ({1}/{2}/{3}, {4} CS, {5} gold): {6}!",
            &[champ, &k_s, &d_s, &a_s, &cs_s, &gold_s, &recommendation],
        );

        Some(BuildEvaluation {
            champion_name: champ.to_string(),
            game_minutes: mins,
            kills: k,
            deaths: d,
            assists: a,
            creep_score: cs,
            current_gold: gold,
            items_summary,
            recommendation,
            prompt_line,
            offline_summary,
        })
    }

    /// Simulated death prompt for local smoke checks.
    pub fn build_simulated_death_prompt(messages: &AiMessages) -> String {
        let hint = compute_recommendation_hint(
            LolEventType::PlayerDeath,
            14,
            1,
            4,
            2,
            78,
            "Just died",
            messages,
        );
        format_prompt("Yasuo", 14, 1, 4, 2, 78, "Just died", Some(&hint))
    }

    /// Simulated match JSON for local validation and tests.
    pub fn build_simulated_match_json() -> &'static str {
        r#"{"activePlayer":{"summonerName":"AllanPlayer","riotIdGameName":"AllanPlayer","riotId":"AllanPlayer#BR1","level":11,"currentGold":1650},"gameData":{"gameTime":920.0},"allPlayers":[{"summonerName":"AllanPlayer","riotIdGameName":"AllanPlayer","riotId":"AllanPlayer#BR1","championName":"Yasuo","team":"ORDER","scores":{"kills":2,"deaths":4,"assists":2,"creepScore":96},"items":[{"itemID":3006,"displayName":"Grevas do Berserker","slot":0},{"itemID":3153,"displayName":"Espada do Rei Destruido","slot":1}]},{"summonerName":"LuxMain","riotIdGameName":"LuxMain","championName":"Lux","team":"CHAOS","scores":{"kills":7,"deaths":1,"assists":4,"creepScore":112},"items":[]},{"summonerName":"TopAatrox","riotIdGameName":"TopAatrox","championName":"Aatrox","team":"CHAOS","scores":{"kills":4,"deaths":2,"assists":1,"creepScore":108},"items":[]}],"events":{"Events":[]}}"#
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_recommendation_hint(
    event_type: LolEventType,
    minutes: i32,
    k: i32,
    d: i32,
    _a: i32,
    cs: i32,
    event_desc: &str,
    messages: &AiMessages,
) -> String {
    let cs_per_min = if minutes >= 5 {
        cs as f64 / minutes as f64
    } else {
        6.0
    };
    let desc_lower = event_desc.to_ascii_lowercase();
    match event_type {
        LolEventType::MatchStart => {
            messages.get("AiLolHintStart", "focus on farming and early vision")
        }
        LolEventType::PlayerDeath => {
            if d >= 2 && k <= d {
                messages.get("AiLolHintPlaySafe", "play safe and ward your lane")
            } else if minutes <= 4 {
                messages.get("AiLolHintEarlyGank", "watch out for early ganks")
            } else {
                messages.get("AiLolHintReset", "reset and avoid solo fights")
            }
        }
        LolEventType::Multikill | LolEventType::PlayerKill => {
            if k >= d + 2 {
                messages.get("AiLolHintSnowball", "press your advantage on objectives")
            } else {
                messages.get("AiLolHintSpendGold", "reset and spend your gold")
            }
        }
        LolEventType::Objective => {
            if desc_lower.contains("enemy") || desc_lower.contains("lost") {
                messages.get("AiLolHintRiverVision", "control river vision")
            } else {
                messages.get("AiLolHintSnowball", "press your advantage on objectives")
            }
        }
        LolEventType::PlayerAssist => {
            messages.get("AiLolHintHelpTeam", "help your team around objectives")
        }
        LolEventType::TimeMilestone => {
            if cs_per_min < 5.5 && minutes >= 10 {
                messages.get("AiLolHintFarm", "focus on improving your farm")
            } else if d > k + 1 {
                messages.get("AiLolHintPlaySafe", "play safe and ward your lane")
            } else {
                messages.get(
                    "AiLolHintKeepPace",
                    "control river vision and keep the pace",
                )
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn format_prompt(
    champ: &str,
    minutes: i32,
    k: i32,
    d: i32,
    a: i32,
    cs: i32,
    event_desc: &str,
    hint: Option<&str>,
) -> String {
    let mut base = format!(
        "Game: LoL | Champion: {champ} | Time: {}m | KDA: {k}/{d}/{a} | CS: {cs} | Event: {event_desc}",
        minutes.max(0)
    );
    if let Some(h) = hint.map(str::trim).filter(|s| !s.is_empty()) {
        base.push_str(" | Hint: ");
        base.push_str(h);
    }
    base.push_str(" | Format: ACTION|PHRASE");
    base
}

fn inspect_items(me: &Value) -> (String, bool, bool, bool, bool, bool) {
    let items = me
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut item_names = Vec::new();
    let mut has_boots = false;
    let mut has_anti_heal = false;
    let mut has_pen = false;
    let mut has_armor = false;
    let mut has_mr = false;

    for it in items {
        let slot = json_i32(it, "slot", -1);
        if slot == 6 {
            continue;
        }
        let id = json_i32(it, "itemID", 0);
        let raw_name = json_str(it, "displayName");
        let name = if raw_name.is_empty() {
            format!("Item {id}")
        } else {
            raw_name.to_string()
        };
        let low = name.to_ascii_lowercase();
        if [
            "ward", "trinket", "potion", "pocao", "totem", "lens", "farsight",
        ]
        .iter()
        .any(|skip| low.contains(skip))
        {
            continue;
        }
        item_names.push(name);
        if is_boots_item(id, &low) {
            has_boots = true;
        }
        if is_anti_heal_item(id, &low) {
            has_anti_heal = true;
        }
        if is_pen_item(id, &low) {
            has_pen = true;
        }
        if is_armor_item(id, &low) {
            has_armor = true;
        }
        if is_mr_item(id, &low) {
            has_mr = true;
        }
    }

    let summary = if item_names.is_empty() {
        "no items".to_string()
    } else {
        item_names.join(", ")
    };
    (
        summary,
        has_boots,
        has_anti_heal,
        has_pen,
        has_armor,
        has_mr,
    )
}

#[allow(clippy::type_complexity)]
fn inspect_enemies(
    all_players: &[Value],
    my_team: &str,
) -> (
    usize,
    bool,
    usize,
    Option<(String, i32)>,
    Option<(String, i32)>,
) {
    let mut healing_enemies = 0usize;
    let mut fed_healer = false;
    let mut tank_enemies = 0usize;
    let mut fed_ap: Option<(String, i32)> = None;
    let mut fed_ad: Option<(String, i32)> = None;

    for p in all_players {
        let team = json_str(p, "team");
        if !my_team.is_empty() && my_team == team {
            continue;
        }
        let e_champ = json_str(p, "championName");
        let e_low = e_champ.to_ascii_lowercase();
        let es = p.get("scores").unwrap_or(&Value::Null);
        let ek = json_i32(es, "kills", 0);
        let ed = json_i32(es, "deaths", 0);
        let is_fed = ek >= 4 && ek >= ed + 2;

        if HEALING_CHAMPS.contains(&e_low.as_str()) {
            healing_enemies += 1;
            if is_fed {
                fed_healer = true;
            }
        }
        if TANK_CHAMPS.contains(&e_low.as_str()) {
            tank_enemies += 1;
        }
        if is_fed
            && AP_THREAT_CHAMPS.contains(&e_low.as_str())
            && fed_ap.as_ref().map_or(true, |(_, best)| ek > *best)
        {
            fed_ap = Some((e_champ.to_string(), ek));
        }
        if is_fed
            && AD_THREAT_CHAMPS.contains(&e_low.as_str())
            && fed_ad.as_ref().map_or(true, |(_, best)| ek > *best)
        {
            fed_ad = Some((e_champ.to_string(), ek));
        }
    }

    (healing_enemies, fed_healer, tank_enemies, fed_ap, fed_ad)
}

fn is_boots_item(id: i32, low: &str) -> bool {
    matches!(id, 1001 | 3006 | 3009 | 3020 | 3047 | 3111 | 3117 | 3158)
        || ["boot", "bota", "greave", "tread", "steelcap", "sorcerer"]
            .iter()
            .any(|k| low.contains(k))
}

fn is_anti_heal_item(id: i32, low: &str) -> bool {
    matches!(id, 3123 | 3033 | 3165 | 3075 | 3076 | 3916 | 6609)
        || [
            "executioner",
            "carrasco",
            "mortal reminder",
            "lembrete mortal",
            "morellonomicon",
            "thornmail",
            "espinhos",
            "bramble",
            "colete espinhoso",
            "oblivion",
            "chainsword",
            "serrespada",
        ]
        .iter()
        .any(|k| low.contains(k))
}

fn is_pen_item(id: i32, low: &str) -> bool {
    matches!(
        id,
        3035 | 3036 | 3033 | 3135 | 3137 | 6694 | 3071 | 6692 | 4645
    ) || [
        "last whisper",
        "dominik",
        "mortal reminder",
        "void staff",
        "cajado do vazio",
        "cryptbloom",
        "serylda",
        "cleaver",
        "cutelo",
        "shadowflame",
    ]
    .iter()
    .any(|k| low.contains(k))
}

fn is_armor_item(id: i32, low: &str) -> bool {
    matches!(
        id,
        3075 | 3076 | 3026 | 6333 | 3143 | 3742 | 3157 | 3110 | 3068 | 3082
    ) || [
        "guardian angel",
        "anjo guardiao",
        "death's dance",
        "danca da morte",
        "zhonya",
        "thornmail",
        "randuin",
        "dead man",
        "frozen heart",
        "sunfire",
        "armor",
        "armadura",
    ]
    .iter()
    .any(|k| low.contains(k))
}

fn is_mr_item(id: i32, low: &str) -> bool {
    matches!(
        id,
        3156 | 3155 | 3139 | 3140 | 3091 | 3065 | 4401 | 3102 | 2504 | 6664
    ) || [
        "maw",
        "hexdrinker",
        "wit's end",
        "limite da razao",
        "mercurial",
        "quicksilver",
        "visage",
        "force of nature",
        "banshee",
        "kaenic",
        "rookern",
        "negatron",
    ]
    .iter()
    .any(|k| low.contains(k))
}

fn json_str<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn json_i32(v: &Value, key: &str, fallback: i32) -> i32 {
    v.get(key)
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
        .map(|n| n as i32)
        .unwrap_or(fallback)
}

fn json_f64(v: &Value, key: &str, fallback: f64) -> f64 {
    v.get(key)
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .unwrap_or(fallback)
}

fn strip_tag(name: &str) -> String {
    let trimmed = name.trim();
    match trimmed.split_once('#') {
        Some((head, _)) if !head.is_empty() => head.trim().to_string(),
        _ => trimmed.to_string(),
    }
}

fn first_non_empty(values: &[&str]) -> String {
    for v in values {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_self_signed_tls_only_for_loopback_hosts() {
        assert!(is_local_host(
            "https://127.0.0.1:2999/liveclientdata/allgamedata"
        ));
        assert!(is_local_host(
            "https://localhost:2999/liveclientdata/allgamedata"
        ));
        assert!(!is_local_host(
            "https://example.com/liveclientdata/allgamedata"
        ));
    }

    #[test]
    fn evaluates_simulated_match_build_with_gold_and_anti_heal_tips() {
        let msgs = AiMessages::default();
        let eval = LolGameStateTracker::evaluate_match_and_build(
            LolGameStateTracker::build_simulated_match_json(),
            &msgs,
        )
        .unwrap();
        assert_eq!(eval.champion_name, "Yasuo");
        assert_eq!(eval.current_gold, 1650);
        assert!(eval.recommendation.contains("1650"));
        assert!(eval.recommendation.contains("anti-heal"));
        assert!(eval.prompt_line.contains("Format: ACTION|PHRASE"));
    }

    #[test]
    fn tracks_match_start_death_multikill_and_three_miss_reset() {
        let msgs = AiMessages::default();
        let mut tracker = LolGameStateTracker::new();

        let s1 = LolGameStateTracker::build_simulated_match_json();
        let ev1 = tracker.update_from_json(Some(s1), &msgs).unwrap();
        assert_eq!(ev1.event_type, LolEventType::MatchStart);
        assert!(tracker.is_in_game());

        let s2 = r#"{"activePlayer":{"riotIdGameName":"AllanPlayer","level":12},"gameData":{"gameTime":960.0},"allPlayers":[{"riotIdGameName":"AllanPlayer","championName":"Yasuo","team":"ORDER","scores":{"kills":2,"deaths":5,"assists":2,"creepScore":100},"items":[]}],"events":{"Events":[{"EventID":10,"EventName":"ChampionKill","KillerName":"LuxMain","VictimName":"AllanPlayer"}]}}"#;
        let ev2 = tracker.update_from_json(Some(s2), &msgs).unwrap();
        assert_eq!(ev2.event_type, LolEventType::PlayerDeath);
        assert_eq!(tracker.last_processed_event_id(), 10);

        let s3 = r#"{"activePlayer":{"riotIdGameName":"AllanPlayer","level":12},"gameData":{"gameTime":990.0},"allPlayers":[{"riotIdGameName":"AllanPlayer","championName":"Yasuo","team":"ORDER","scores":{"kills":4,"deaths":5,"assists":2,"creepScore":104},"items":[]}],"events":{"Events":[{"EventID":11,"EventName":"Multikill","KillerName":"AllanPlayer","KillStreak":2}]}}"#;
        let ev3 = tracker.update_from_json(Some(s3), &msgs).unwrap();
        assert_eq!(ev3.event_type, LolEventType::Multikill);
        assert!(ev3.description.contains("Double Kill"));

        tracker.on_poll_missed();
        tracker.on_poll_missed();
        assert!(tracker.is_in_game());
        tracker.on_poll_missed();
        assert!(!tracker.is_in_game());
    }
}
