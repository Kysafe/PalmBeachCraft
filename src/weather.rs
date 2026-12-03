use bevy::prelude::*;

/// Stan pogody — losowy event deszczu sterujący smugami ekranowymi i kałużami Overdrive.
///
/// Zasada:
/// - deszcz występuje losowo tylko w trybie gry (Playing),
/// - co `CHECK_INTERVAL` losujemy szansę `RAIN_CHANCE`,
/// - gdy zacznie padać, losujemy długość burzy 45–180s,
/// - `rain_intensity` to bieżąca intensywność 0..1 (szybkie narastanie/zanikanie),
/// - `wetness` to zawilgocenie gruntu 0..1 (powolne schnięcie — kałuże zostają chwilę po deszczu).
/// `rain::RainPlugin` tworzy przestrzenne krople wokół kamery, a materiał terenu
/// używa `overdrive_wetness` i `rain_intensity` dla kałuż w presetach Overdrive.
#[derive(Resource, Debug)]
pub struct WeatherState {
    /// Czy aktualnie leci deszcz
    pub is_raining: bool,
    /// Wygładzona intensywność deszczu 0..1 (do falowania tafli)
    pub intensity: f32,
    /// Zawilgocenie gruntu 0..1 — steruje widocznością kałuż (wolne schnięcie)
    pub wetness: f32,
    /// Pozostały czas bieżącego stanu (deszcz / przerwa do kolejnego losowania)
    timer: f32,
    /// Timer do kolejnego rzutu kością na deszcz
    next_check: f32,
    /// PRNG seed — xorshift64
    rng: u64,
    /// Ile razy padało (statystyka / debug)
    pub rain_count: u32,
    /// Chwilowy rozbłysk pioruna 0..1.
    lightning: f32,
    lightning_age: f32,
    lightning_duration: f32,
    lightning_next: f32,
    frozen_clear: bool,
}

impl Default for WeatherState {
    fn default() -> Self {
        // seed z czasu systemowego — wystarczy dla efektu wizualnego
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E3779B97F4A7C15)
            | 1;
        Self {
            is_raining: false,
            intensity: 0.0,
            wetness: 0.0,
            timer: 0.0,
            next_check: 8.0, // pierwsze sprawdzenie po 8s od startu — nie od razu
            rng: seed,
            rain_count: 0,
            lightning: 0.0,
            lightning_age: 0.0,
            lightning_duration: 0.0,
            lightning_next: 6.0,
            frozen_clear: false,
        }
    }
}

impl WeatherState {
    // ——— public helpers dla shadera / UI ———

    /// Intensywność do shadera: 0 gdy nie pada, 0.25..1.0 gdy pada.
    pub fn rain_intensity(&self) -> f32 {
        self.intensity
    }

    /// Zawilgocenie do shadera: 0..1 (kałuże). Po deszczu powoli spada.
    pub fn wetness(&self) -> f32 {
        self.wetness
    }

    /// Chwilowy rozbłysk pioruna 0..1 (RT lightning).
    pub fn lightning(&self) -> f32 {
        self.lightning
    }

    /// Ile sekund do kolejnego losowania (UI F3)
    pub fn next_check_secs(&self) -> f32 {
        self.next_check.max(0.0)
    }

    /// Ręczne wymuszenie — przydatne do debug / komendy.
    pub fn force_rain(&mut self, duration_secs: f32) {
        self.start_rain(duration_secs.max(5.0));
        // Debug-triggered rain should be visible/audible immediately, not after
        // the natural weather ramp finishes.
        self.intensity = self.intensity.max(0.75);
    }
    pub fn force_clear(&mut self) {
        self.is_raining = false;
        self.intensity = 0.0;
        self.timer = 10.0;
        self.next_check = 12.0;
        self.lightning = 0.0;
        self.lightning_age = 0.0;
        self.lightning_duration = 0.0;
    }

    pub fn set_frozen_clear(&mut self, frozen: bool) {
        self.frozen_clear = frozen;
        if frozen {
            self.force_clear();
            self.wetness = 0.0;
        }
    }

    // ——— internals ———

    #[inline]
    fn rng_u64(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    #[inline]
    fn rng_f32(&mut self) -> f32 {
        // 24-bit mantissa -> [0,1)
        ((self.rng_u64() >> 40) as f32) / 16_777_216.0
    }
    #[inline]
    fn rng_range(&mut self, min: f32, max: f32) -> f32 {
        min + self.rng_f32() * (max - min)
    }

    fn start_rain(&mut self, duration: f32) {
        self.is_raining = true;
        self.timer = duration;
        self.rain_count += 1;
        self.lightning_next = self.rng_range(4.0, 10.0);
        info!(
            "Weather: deszcz start (#{}) na {:.0}s — kałuże Overdrive aktywne",
            self.rain_count, duration
        );
    }

    fn stop_rain(&mut self) {
        self.is_raining = false;
        self.lightning = 0.0;
        self.lightning_age = 0.0;
        self.lightning_duration = 0.0;
        // po deszczu daj cooldown 60–150s zanim znów losujemy
        self.next_check = self.rng_range(30.0, 75.0);
        info!(
            "Weather: deszcz koniec — schnięcie kałuż, kolejny check za {:.0}s",
            self.next_check
        );
    }

    /// Losowe, kilkusekundowe rozbłyski podczas mocnego deszczu. Obwiednia
    /// składa się z trzech impulsów, więc wygląda jak prawdziwy piorun,
    /// a nie jak przełącznik światła.
    fn update_lightning(&mut self, dt: f32) {
        if self.lightning_age < self.lightning_duration {
            self.lightning_age += dt;
            let t = self.lightning_age;
            let pulse = |center: f32, width: f32, amplitude: f32| {
                let x = (t - center) / width;
                amplitude * (-x * x).exp()
            };
            self.lightning = (pulse(0.0, 0.055, 1.0)
                + pulse(0.16, 0.045, 0.75)
                + pulse(0.34, 0.070, 0.55))
                .clamp(0.0, 1.0);
            if self.lightning_age >= self.lightning_duration {
                self.lightning = 0.0;
            }
            return;
        }

        self.lightning = 0.0;
        if self.is_raining && self.intensity > 0.45 {
            self.lightning_next -= dt;
            if self.lightning_next <= 0.0 {
                self.lightning_age = 0.0;
                self.lightning_duration = 0.55;
                self.lightning_next = self.rng_range(6.0, 16.0);
            }
        }
    }
}

/// System — tick pogody. Uruchamiany co klatkę w `Update`.
pub fn update_weather(
    time: Res<Time>,
    session: Res<crate::GameSession>,
    mut weather: ResMut<WeatherState>,
    keyboard: Res<ButtonInput<KeyCode>>,
) {
    let _cpu_span = crate::cpu_profile::span("update_weather");
    let dt = time.delta_secs();

    if weather.frozen_clear {
        if weather.is_raining || weather.intensity > 0.0 {
            weather.force_clear();
            weather.wetness = 0.0;
        }
        return;
    }

    // Debug toggle: Alt+R = wymuś deszcz / przerwij (tylko w grze, nie koliduje z F6 Dawn)
    if session.screen == crate::AppScreen::Playing
        && (keyboard.pressed(KeyCode::AltLeft) || keyboard.pressed(KeyCode::AltRight))
        && keyboard.just_pressed(KeyCode::KeyR)
    {
        if weather.is_raining {
            weather.force_clear();
            info!("Weather: debug Alt+R — deszcz przerwany");
        } else {
            let dur = weather.rng_range(60.0, 150.0);
            weather.force_rain(dur);
            info!("Weather: debug Alt+R — deszcz wymuszony");
        }
    }

    // Pauza poza grą (menu / loading) — zamroź timery, ale nie resetuj schnięcia
    if session.screen != crate::AppScreen::Playing {
        return;
    }
    weather.update_lightning(dt);

    const CHECK_INTERVAL: f32 = 30.0;
    const RAIN_CHANCE: f32 = 0.22; // 22% co 30s → średnio co ~2.3 min przerwy
    const RAIN_MIN: f32 = 45.0;
    const RAIN_MAX: f32 = 180.0;
    const SOAK_RATE: f32 = 1.2;  // zawilgacanie gdy pada
    const DRY_RATE: f32 = 0.012; // schnięcie po deszczu (~80s do wyschnięcia)
    const INTENSITY_UP: f32 = 2.0;
    const INTENSITY_DOWN: f32 = 1.0;

    if weather.is_raining {
        weather.timer -= dt;
        // cel intensywności z lekkim szumem — burza faluje
        let target = weather.rng_range(0.55, 1.0);
        // lerp w stronę target z jitterem
        let up = (target - weather.intensity).max(0.0);
        weather.intensity = (weather.intensity + up * INTENSITY_UP * dt).clamp(0.0, 1.0);
        // minimalny floor gdy pada
        if weather.intensity < 0.35 {
            weather.intensity = (weather.intensity + INTENSITY_UP * dt * 0.5).min(0.45);
        }

        // wetness narasta szybko w trakcie deszczu
        weather.wetness = (weather.wetness + SOAK_RATE * dt * (0.6 + weather.intensity * 0.5))
            .min(1.0);

        if weather.timer <= 0.0 {
            weather.stop_rain();
        }
    } else {
        // nie pada — intensywność szybko spada
        weather.intensity = (weather.intensity - INTENSITY_DOWN * dt).max(0.0);

        // wetness schnie powoli — kałuże zostają chwilę po burzy
        weather.wetness = (weather.wetness - DRY_RATE * dt).max(0.0);

        weather.next_check -= dt;
        if weather.next_check <= 0.0 {
            weather.next_check = CHECK_INTERVAL;
            let roll = weather.rng_f32();
            if roll < RAIN_CHANCE {
                let dur = weather.rng_range(RAIN_MIN, RAIN_MAX);
                weather.start_rain(dur);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_default_is_dry() {
        let w = WeatherState::default();
        assert!(!w.is_raining);
        assert_eq!(w.intensity, 0.0);
        assert_eq!(w.wetness, 0.0);
        assert_eq!(w.lightning(), 0.0);
    }

    #[test]
    fn lightning_only_triggers_in_rain_and_clear_resets_it() {
        let mut w = WeatherState::default();
        w.lightning_next = 0.0;
        w.update_lightning(0.1);
        assert_eq!(w.lightning(), 0.0);
        w.force_rain(10.0);
        w.lightning_next = 0.0;
        w.update_lightning(0.01);
        w.update_lightning(0.01);
        assert!(w.lightning() > 0.0);
        w.force_clear();
        assert_eq!(w.lightning(), 0.0);
    }

    #[test]
    fn forced_rain_is_immediately_visible_and_clear_resets_it() {
        let mut w = WeatherState::default();
        w.force_rain(10.0);
        assert!(w.is_raining);
        assert_eq!(w.intensity, 0.75);

        w.force_clear();
        assert!(!w.is_raining);
        assert_eq!(w.intensity, 0.0);
    }
}
