//! Tasti fisici del telefono (volume e accensione) letti da evdev,
//! in un thread: i Lumia li espongono come gpio-keys o pm8941-pwrkey.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    VolumeUp,
    VolumeDown,
    Power,
    PowerLong,
    /// Power and volume down together: a screenshot
    Screenshot,
    /// Hardware Home key (KEY_HOME, KEY_HOMEPAGE): back to the home screen
    Home,
    /// Hardware Back key (KEY_BACK): one step back, as the back gesture
    Back,
    /// Hardware Menu / recent apps key (KEY_MENU, KEY_APPSELECT): the app
    /// switcher, as the recents button
    Recents,
}

/// A device's own navigation keys: see docs/PORTING.md
const NAV_CONF: &str = "/etc/cheip/navkeys.conf";

/// Which evdev codes are Back, Home and Recents on this device
pub struct NavMap(Vec<(u16, Key)>);

impl Default for NavMap {
    fn default() -> Self {
        // KEY_HOME, KEY_HOMEPAGE, KEY_BACK, KEY_MENU, KEY_APPSELECT
        Self(vec![(102, Key::Home), (172, Key::Home), (158, Key::Back), (139, Key::Recents), (0x244, Key::Recents)])
    }
}

impl NavMap {
    /// The defaults, changed by lines "code = back|home|recents|none" (code in
    /// decimal or 0x hex, `#` starts a comment). Power and volume keep their
    /// job; a line that does not read is skipped
    pub fn parse(conf: &str) -> Self {
        let mut map = Self::default();
        for line in conf.lines() {
            let line = line.split('#').next().unwrap_or("");
            let Some((code, action)) = line.split_once('=') else { continue };
            let code = code.trim();
            let code = match code.strip_prefix("0x") {
                Some(hex) => u16::from_str_radix(hex, 16),
                None => code.parse(),
            };
            // KEY_VOLUMEDOWN, KEY_VOLUMEUP, KEY_POWER
            let Ok(code) = code else { continue };
            if (114..=116).contains(&code) {
                continue;
            }
            let key = match action.trim() {
                "back" => Some(Key::Back),
                "home" => Some(Key::Home),
                "recents" => Some(Key::Recents),
                "none" => None,
                _ => continue,
            };
            map.0.retain(|&(c, _)| c != code);
            if let Some(key) = key {
                map.0.push((code, key));
            }
        }
        map
    }

    pub fn get(&self, code: u16) -> Option<Key> {
        self.0.iter().find(|&&(c, _)| c == code).map(|&(_, k)| k)
    }

    /// The action of an evdev key event: on the press only, never on the
    /// release (0) or a repeat (2)
    pub fn action(&self, code: u16, value: i32) -> Option<Key> {
        if value == 1 { self.get(code) } else { None }
    }

    /// Codes mapped to `key`, or to any action when `None`
    pub fn codes(&self, key: Option<Key>) -> impl Iterator<Item = u16> + '_ {
        self.0.iter().filter(move |&&(_, k)| key.is_none_or(|want| want == k)).map(|&(c, _)| c)
    }
}

/// Power held right now (the keys sit on two input devices: the combo for a
/// screenshot needs both)
static POWER_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VOLDOWN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The power press under way: its id, bit 31 once it is used (long press or
/// screenshot) so its release is not a short press too
static POWER_HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Seconds since the epoch of the last touch or key (screen timeout)
pub static LAST_ACTIVITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Home and Back keys found when the shell started (Galaxy S4: Home pressed,
/// Back touched, on two devices; the touch keys below a Redmi 4A's screen):
/// navigation can then leave the screen
static NAV_KEYS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn has_nav_keys() -> bool {
    NAV_KEYS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Seconds since the shell started, on a monotonic clock: setting the date or
/// time must not look like hours of inactivity and turn the screen off
pub fn mono_secs() -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(web_time::Instant::now).elapsed().as_secs() + 1
}

/// Milliseconds on the same clock (double presses)
pub fn mono_ms() -> u64 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(web_time::Instant::now).elapsed().as_millis() as u64 + 1
}

pub fn touch_activity() {
    LAST_ACTIVITY.store(mono_secs(), std::sync::atomic::Ordering::Relaxed);
}

/// Tracks multi-touch slots across an evdev stream to detect a 3-finger downward
/// swipe (`dy >= 180` across 3 active slots, 1.5s debounce).
pub struct ThreeFingerSwipe {
    active: [bool; 10],
    start_y: [i32; 10],
    cur_y: [i32; 10],
    slot: usize,
    fired: bool,
    last_shot_ms: u64,
}

impl Default for ThreeFingerSwipe {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreeFingerSwipe {
    pub fn new() -> Self {
        Self { active: [false; 10], start_y: [-1; 10], cur_y: [-1; 10], slot: 0, fired: false, last_shot_ms: 0 }
    }

    pub fn feed(&mut self, kind: u16, code: u16, value: i32, now_ms: u64) -> bool {
        const EV_SYN: u16 = 0x00;
        const EV_KEY: u16 = 0x01;
        const EV_ABS: u16 = 0x03;
        const ABS_MT_SLOT: u16 = 0x2f;
        const ABS_MT_POSITION_Y: u16 = 0x36;
        const ABS_MT_TRACKING_ID: u16 = 0x39;
        const BTN_TOUCH: u16 = 330;
        if kind == EV_ABS {
            match code {
                ABS_MT_SLOT => self.slot = (value.max(0) as usize).min(9),
                ABS_MT_TRACKING_ID => {
                    if value >= 0 {
                        self.active[self.slot] = true;
                        self.start_y[self.slot] = -1;
                        self.cur_y[self.slot] = -1;
                    } else {
                        self.active[self.slot] = false;
                        if self.active.iter().filter(|&&a| a).count() < 3 {
                            self.fired = false;
                        }
                    }
                }
                ABS_MT_POSITION_Y => {
                    self.cur_y[self.slot] = value;
                    if self.start_y[self.slot] < 0 {
                        self.start_y[self.slot] = value;
                    }
                }
                _ => {}
            }
        } else if kind == EV_KEY && code == BTN_TOUCH && value == 0 {
            self.active = [false; 10];
            self.fired = false;
        } else if kind == EV_SYN && code == 0 && !self.fired {
            let down_count = (0..10)
                .filter(|&i| self.active[i] && self.start_y[i] >= 0 && self.cur_y[i] - self.start_y[i] >= 180)
                .count();
            if down_count >= 3 && now_ms.saturating_sub(self.last_shot_ms) >= 1500 {
                self.fired = true;
                self.last_shot_ms = now_ms;
                return true;
            }
        }
        false
    }
}

#[cfg(feature = "native")]
pub fn listen<F: Fn(Key) + Send + Sync + Clone + 'static>(on_key: F) {
    use crate::evdev_lite::{enumerate, EV_KEY, KEY_A, KEY_POWER, KEY_VOLUMEDOWN, KEY_VOLUMEUP};
    touch_activity();
    let nav = std::sync::Arc::new(NavMap::parse(&std::fs::read_to_string(NAV_CONF).unwrap_or_default()));
    let (mut home, mut back) = (false, false);
    for mut dev in enumerate() {
        // a keyboard's Home is a text key, not the phone's
        if !dev.has_key(KEY_A) {
            home |= nav.codes(Some(Key::Home)).any(|c| dev.has_key(c));
            back |= nav.codes(Some(Key::Back)).any(|c| dev.has_key(c));
        }
        if !(dev.has_key(KEY_VOLUMEUP) || dev.has_key(KEY_VOLUMEDOWN) || dev.has_key(KEY_POWER) || nav.codes(None).any(|c| dev.has_key(c))) {
            // Touchscreen and the rest: track activity + 3-finger swipe-down screenshot
            let on_touch = on_key.clone();
            let _ = std::thread::Builder::new().name("touch-watch".into()).spawn(move || {
                let mut swipe = ThreeFingerSwipe::new();
                loop {
                    let Ok(events) = dev.read_events() else { return };
                    touch_activity();
                    for ev in events {
                        if swipe.feed(ev.kind, ev.code, ev.value, mono_ms()) {
                            on_touch(Key::Screenshot);
                        }
                    }
                }
            });
            continue;
        }
        let on_key = on_key.clone();
        let nav = nav.clone();
        // Power: short press on release, long press after 600 ms held
        let held = &POWER_HELD;
        let _ = std::thread::Builder::new().name("keys".into()).spawn(move || loop {
            let Ok(events) = dev.read_events() else { return };
            for ev in events {
                if ev.kind != EV_KEY {
                    continue;
                }
                touch_activity();
                if ev.code == KEY_POWER {
                    use std::sync::atomic::Ordering::SeqCst;
                    if ev.value == 1 {
                        POWER_DOWN.store(true, SeqCst);
                        let id = (held.fetch_add(1, SeqCst) + 1) & 0x7fff_ffff;
                        held.store(id, SeqCst);
                        if VOLDOWN_DOWN.load(SeqCst) {
                            held.store(id | 0x8000_0000, SeqCst);
                            on_key(Key::Screenshot);
                            continue;
                        }
                        let on_key = on_key.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(600));
                            // Still the same press and not released: long press
                            if held.compare_exchange(id, id | 0x8000_0000, SeqCst, SeqCst).is_ok() {
                                on_key(Key::PowerLong);
                            }
                        });
                    } else if ev.value == 0 {
                        POWER_DOWN.store(false, SeqCst);
                        let v = held.load(SeqCst);
                        if v & 0x8000_0000 == 0 {
                            // Released before 600 ms: short press. Bump so the timer sees a new id
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                            on_key(Key::Power);
                        } else {
                            held.store((v + 1) & 0x7fff_ffff, SeqCst);
                        }
                    }
                    continue;
                }
                if ev.code == KEY_VOLUMEDOWN {
                    use std::sync::atomic::Ordering::SeqCst;
                    VOLDOWN_DOWN.store(ev.value != 0, SeqCst);
                    if ev.value == 1 && POWER_DOWN.load(SeqCst) {
                        // the power press becomes part of the screenshot
                        POWER_HELD.fetch_or(0x8000_0000, SeqCst);
                        on_key(Key::Screenshot);
                        continue;
                    }
                    if ev.value == 2 && POWER_DOWN.load(SeqCst) {
                        continue;
                    }
                }
                // Solo la pressione (1) e la ripetizione (2), non il rilascio
                if ev.value == 0 {
                    continue;
                }
                match ev.code {
                    KEY_VOLUMEUP => on_key(Key::VolumeUp),
                    KEY_VOLUMEDOWN => on_key(Key::VolumeDown),
                    code => {
                        if let Some(k) = nav.action(code, ev.value) {
                            on_key(k);
                        }
                    }
                }
            }
        });
    }
    NAV_KEYS.store(home && back, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "native"))]
pub fn listen<F: Fn(Key) + Send + Sync + Clone + 'static>(_on_key: F) {}

#[cfg(test)]
mod tests {
    use super::{Key, NavMap, ThreeFingerSwipe};
    const EV_SYN: u16 = 0x00;
    const EV_KEY: u16 = 0x01;
    const EV_ABS: u16 = 0x03;
    const ABS_MT_SLOT: u16 = 0x2f;
    const ABS_MT_POSITION_Y: u16 = 0x36;
    const ABS_MT_TRACKING_ID: u16 = 0x39;

    fn touch_down(s: &mut ThreeFingerSwipe, slots: &[(i32, i32)], now: u64) -> bool {
        let mut fired = false;
        for (i, &(tid, y)) in slots.iter().enumerate() {
            let _ = s.feed(EV_ABS, ABS_MT_SLOT, i as i32, now);
            let _ = s.feed(EV_ABS, ABS_MT_TRACKING_ID, tid, now);
            let _ = s.feed(EV_ABS, ABS_MT_POSITION_Y, y, now);
        }
        fired |= s.feed(EV_SYN, 0, 0, now);
        fired
    }

    fn touch_move(s: &mut ThreeFingerSwipe, ys: &[i32], now: u64) -> bool {
        for (i, &y) in ys.iter().enumerate() {
            let _ = s.feed(EV_ABS, ABS_MT_SLOT, i as i32, now);
            let _ = s.feed(EV_ABS, ABS_MT_POSITION_Y, y, now);
        }
        s.feed(EV_SYN, 0, 0, now)
    }

    #[test]
    fn three_finger_swipe_triggers_with_cooldown_and_rearms() {
        let mut s = ThreeFingerSwipe::new();
        // Omit ABS_MT_SLOT for slot 0 on first touch (defaults to 0), then slots 1 & 2
        assert!(!s.feed(EV_ABS, ABS_MT_TRACKING_ID, 1, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 500, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 1, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_TRACKING_ID, 2, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 500, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 2, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_TRACKING_ID, 3, 2000));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 500, 2000));
        assert!(!s.feed(EV_SYN, 0, 0, 2000));

        // Swipe down >= 180 on all 3 fingers -> triggers once
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 0, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 720, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 1, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 720, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_SLOT, 2, 2050));
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 720, 2050));
        assert!(s.feed(EV_SYN, 0, 0, 2050));

        // Further movement during same gesture does not re-fire
        assert!(!s.feed(EV_ABS, ABS_MT_POSITION_Y, 900, 2100));
        assert!(!s.feed(EV_SYN, 0, 0, 2100));

        // Lift fingers via BTN_TOUCH=0 and try within 1500ms cooldown -> blocked
        assert!(!s.feed(EV_KEY, 330, 0, 2200));
        assert!(!touch_down(&mut s, &[(4, 400), (5, 400), (6, 400)], 2300));
        assert!(!touch_move(&mut s, &[650, 650, 650], 2400));

        // After BTN_TOUCH=0 reset + cooldown >= 1500ms -> fires again
        assert!(!s.feed(EV_KEY, 330, 0, 4000));
        assert!(!touch_down(&mut s, &[(7, 400), (8, 400), (9, 400)], 4100));
        assert!(touch_move(&mut s, &[650, 650, 650], 4150));
    }

    #[test]
    fn nav_keys_act_on_press_only() {
        let map = NavMap::default();
        assert_eq!(map.action(158, 1), Some(Key::Back));
        assert_eq!(map.action(172, 1), Some(Key::Home));
        assert_eq!(map.action(0x244, 1), Some(Key::Recents));
        assert_eq!(map.action(158, 0), None);
        assert_eq!(map.action(158, 2), None);
        assert_eq!(map.action(30, 1), None);
    }

    #[test]
    fn nav_conf_adds_changes_and_removes_keys() {
        let map = NavMap::parse("# Search is recents\n217 = recents\n139=back  # menu\n0x244 = none\n114 = home\nfoo = back\n102 = jump\n");
        assert_eq!(map.get(217), Some(Key::Recents));
        assert_eq!(map.get(139), Some(Key::Back));
        assert_eq!(map.get(0x244), None);
        assert_eq!(map.get(114), None);
        assert_eq!(map.get(102), Some(Key::Home));
        assert!(map.codes(Some(Key::Back)).any(|c| c == 139));
    }

    #[test]
    fn two_fingers_do_not_trigger() {
        let mut s = ThreeFingerSwipe::new();
        assert!(!touch_down(&mut s, &[(1, 300), (2, 300)], 2000));
        assert!(!touch_move(&mut s, &[800, 800], 2100));
    }
}
