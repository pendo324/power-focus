use std::collections::HashMap;

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};
use wayland_protocols_plasma::plasma_window_management::client::{
    org_kde_plasma_window::{self as plasma_window, OrgKdePlasmaWindow},
    org_kde_plasma_window_management::{self as plasma_wm, OrgKdePlasmaWindowManagement},
};

// ── Config ────────────────────────────────────────────────────────────────────

/// How to match a string value. Applied case-sensitively.
///
/// In config.toml, specify as an inline table on the `app_id` or `title` key:
///
///   app_id = { contains = "gamescope" }
///   title  = { prefix  = "vim" }
///   app_id = { suffix  = ".firefox" }
///   title  = { regex   = "Path of Exile \\d" }
#[derive(Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
enum MatchConfig {
    Contains(String),
    Prefix(String),
    Suffix(String),
    Regex(String),
}

#[derive(Deserialize, Debug)]
struct RuleConfig {
    profile: String,
    /// Match against the Wayland app_id (set by the application).
    app_id: Option<MatchConfig>,
    /// Match against the window title.
    title: Option<MatchConfig>,
}

#[derive(Deserialize, Debug)]
struct Config {
    /// Profile to apply when no rule matches the focused window, or when no
    /// window is focused at all.
    default_profile: String,
    #[serde(default)]
    rules: Vec<RuleConfig>,
}

// ── Compiled matchers ─────────────────────────────────────────────────────────

enum Matcher {
    Contains(String),
    Prefix(String),
    Suffix(String),
    Regex(Regex),
}

impl Matcher {
    fn from_config(mc: MatchConfig) -> Result<Self> {
        Ok(match mc {
            MatchConfig::Contains(s) => Matcher::Contains(s),
            MatchConfig::Prefix(s) => Matcher::Prefix(s),
            MatchConfig::Suffix(s) => Matcher::Suffix(s),
            MatchConfig::Regex(s) => Matcher::Regex(Regex::new(&s).with_context(|| format!("invalid regex: {s}"))?),
        })
    }

    fn matches(&self, s: &str) -> bool {
        match self {
            Matcher::Contains(p) => s.contains(p.as_str()),
            Matcher::Prefix(p) => s.starts_with(p.as_str()),
            Matcher::Suffix(p) => s.ends_with(p.as_str()),
            Matcher::Regex(r) => r.is_match(s),
        }
    }
}

struct Rule {
    profile: String,
    app_id: Option<Matcher>,
    title: Option<Matcher>,
}

impl Rule {
    fn from_config(rc: RuleConfig) -> Result<Self> {
        Ok(Rule {
            profile: rc.profile,
            app_id: rc.app_id.map(Matcher::from_config).transpose()?,
            title: rc.title.map(Matcher::from_config).transpose()?,
        })
    }

    /// All specified matchers must pass (AND logic). A rule with no matchers
    /// matches every window.
    fn matches(&self, app_id: Option<&str>, title: Option<&str>) -> bool {
        let app_id_ok = match &self.app_id {
            None => true,
            Some(m) => app_id.map(|s| m.matches(s)).unwrap_or(false),
        };
        let title_ok = match &self.title {
            None => true,
            Some(m) => title.map(|s| m.matches(s)).unwrap_or(false),
        };
        app_id_ok && title_ok
    }
}

// ── Wayland state ─────────────────────────────────────────────────────────────

struct WindowState {
    /// Kept alive so the compositor keeps sending events.
    #[allow(dead_code)]
    proxy: OrgKdePlasmaWindow,
    app_id: Option<String>,
    title: Option<String>,
    active: bool,
}

struct AppState {
    plasma_windows: HashMap<ObjectId, WindowState>,
    /// Kept alive so the compositor continues sending window events.
    #[allow(dead_code)]
    plasma_wm: OrgKdePlasmaWindowManagement,
    needs_update: bool,
}

// ── Wayland dispatch ──────────────────────────────────────────────────────────

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for AppState {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<OrgKdePlasmaWindowManagement, ()> for AppState {
    fn event(
        state: &mut Self,
        proxy: &OrgKdePlasmaWindowManagement,
        event: plasma_wm::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let plasma_wm::Event::WindowWithUuid { uuid, .. } = event {
            let win = proxy.get_window_by_uuid(uuid, qh, ());
            state.plasma_windows.insert(win.id(), WindowState {
                proxy: win,
                app_id: None,
                title: None,
                active: false,
            });
        }
    }
}

impl Dispatch<OrgKdePlasmaWindow, ()> for AppState {
    fn event(
        state: &mut Self,
        proxy: &OrgKdePlasmaWindow,
        event: plasma_window::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let id = proxy.id();
        match event {
            plasma_window::Event::AppIdChanged { app_id } => {
                if let Some(w) = state.plasma_windows.get_mut(&id) {
                    w.app_id = Some(app_id);
                    state.needs_update = true;
                }
            }
            plasma_window::Event::TitleChanged { title } => {
                if let Some(w) = state.plasma_windows.get_mut(&id) {
                    w.title = Some(title);
                    state.needs_update = true;
                }
            }
            plasma_window::Event::StateChanged { flags } => {
                if let Some(w) = state.plasma_windows.get_mut(&id) {
                    let newly_active = flags & 0x1 != 0;
                    if newly_active != w.active {
                        w.active = newly_active;
                        state.needs_update = true;
                    }
                }
            }
            plasma_window::Event::Unmapped => {
                state.plasma_windows.remove(&id);
                state.needs_update = true;
                proxy.destroy();
            }
            _ => {}
        }
    }
}

// ── D-Bus / tuned ─────────────────────────────────────────────────────────────

struct Tuned {
    proxy: zbus::blocking::Proxy<'static>,
}

impl Tuned {
    fn connect() -> Result<Self> {
        let conn = zbus::blocking::Connection::system()
            .context("D-Bus system connection failed")?;
        let proxy = zbus::blocking::Proxy::new(
            &conn,
            "com.redhat.tuned",
            "/Tuned",
            "com.redhat.tuned.control",
        ).context("D-Bus proxy creation failed")?;
        Ok(Tuned { proxy })
    }

    fn set(&self, profile: &str) -> Result<()> {
        let (ok, msg): (bool, String) = self.proxy
            .call("switch_profile", &(profile,))
            .with_context(|| format!("D-Bus call switch_profile({profile:?}) failed"))?;
        if !ok {
            anyhow::bail!("tuned rejected profile {profile:?}: {msg}");
        }
        Ok(())
    }

    fn get(&self) -> Result<String> {
        self.proxy
            .call("active_profile", &())
            .context("D-Bus call active_profile() failed")
    }
}

// ── Entry point ───────────────────────────────────────────────────────────────

fn main() -> Result<()> {
    env_logger::init();

    // Config path: $XDG_CONFIG_HOME/power-focus/config.toml or
    // ~/.config/power-focus/config.toml
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var("HOME").expect("HOME not set"))
                .join(".config")
        });
    let config_path = config_dir.join("power-focus/config.toml");

    let config_str = std::fs::read_to_string(&config_path)
        .with_context(|| format!("cannot read config from {}", config_path.display()))?;
    let config: Config = toml::from_str(&config_str).context("invalid config.toml")?;

    let rules: Vec<Rule> = config
        .rules
        .into_iter()
        .map(Rule::from_config)
        .collect::<Result<_>>()?;

    log::info!("default profile: {}", config.default_profile);
    log::info!("loaded {} rule(s)", rules.len());

    // Connect to tuned via D-Bus.
    let ppd = Tuned::connect()?;
    let initial = ppd.get().unwrap_or_else(|e| {
        log::warn!("could not read current profile: {e:#}");
        config.default_profile.clone()
    });
    log::info!("current power profile: {initial}");

    // Connect to Wayland.
    let conn = Connection::connect_to_env().context("Wayland connection failed")?;
    let (globals, mut event_queue) = registry_queue_init::<AppState>(&conn)?;
    let qh = event_queue.handle();

    let plasma_wm = globals
        .bind::<OrgKdePlasmaWindowManagement, AppState, ()>(&qh, 1..=16, ())
        .context(
            "org_kde_plasma_window_management not available — \
             is the desktop file installed and KDE service cache rebuilt?",
        )?;

    let mut app = AppState {
        plasma_windows: HashMap::new(),
        plasma_wm,
        needs_update: false,
    };

    // Two roundtrips: first populates existing windows, second flushes
    // any follow-up events (state, geometry) for those windows.
    event_queue.blocking_dispatch(&mut app)?;
    let _ = event_queue.roundtrip(&mut app);

    let mut current_profile = initial;

    if app.needs_update {
        app.needs_update = false;
        apply(&mut current_profile, &config.default_profile, &rules, &app, &ppd);
    }

    loop {
        match event_queue.blocking_dispatch(&mut app) {
            Ok(_) => {
                if app.needs_update {
                    app.needs_update = false;
                    apply(&mut current_profile, &config.default_profile, &rules, &app, &ppd);
                }
            }
            Err(e) => {
                log::error!("Wayland dispatch error: {e}");
                break;
            }
        }
    }

    Ok(())
}

fn apply(
    current: &mut String,
    default_profile: &str,
    rules: &[Rule],
    app: &AppState,
    ppd: &Tuned,
) {
    let active = app.plasma_windows.values().find(|w| w.active);

    let desired = match active {
        None => default_profile,
        Some(w) => rules
            .iter()
            .find(|r| r.matches(w.app_id.as_deref(), w.title.as_deref()))
            .map(|r| r.profile.as_str())
            .unwrap_or(default_profile),
    };

    if current == desired {
        return;
    }

    log::info!(
        "focus → {} ({:?} / {:?}) → profile {}",
        active.map(|w| w.app_id.as_deref().unwrap_or("?")).unwrap_or("(none)"),
        active.and_then(|w| w.app_id.as_deref()),
        active.and_then(|w| w.title.as_deref()),
        desired,
    );

    // Update current unconditionally so a transient ppd failure doesn't
    // cause a retry on every subsequent window state event.
    *current = desired.to_owned();
    if let Err(e) = ppd.set(desired) {
        log::error!("failed to set profile {desired:?}: {e:#}");
    }
}
