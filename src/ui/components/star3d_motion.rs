//! 图标按压 / 拖拽 / 回弹 / 翻转的框架无关实现：
//! 角度单位为度：X 绕垂直轴，Y 绕水平轴，X2 在模型空间里抬升。

const IDLE_DELAY_SECONDS: f32 = 2.0;
const DENSITY: f32 = 3.0;
const YAW_PER_PIXEL: f32 = 0.5 * DENSITY;
const PITCH_PER_PIXEL: f32 = 0.05 * DENSITY;
const WOBBLE_KEYS: [f32; 10] = [0.0, 2.0, -3.0, 2.0, -1.0, 2.0, -3.0, 2.0, -1.0, 0.0];
const DECK_SIZE: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    X,
    Y,
    X2,
}

impl Channel {
    fn index(self) -> usize {
        match self {
            Channel::X => 0,
            Channel::Y => 1,
            Channel::X2 => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Curve {
    Linear,
    Standard,
    EaseOut,
    EaseOutQuint,
    Overshoot,
    Wobble,
}

#[derive(Clone, Copy)]
struct Track {
    channel: Channel,
    curve: Curve,
    from: f32,
    to: f32,
    delay: f32,
    duration: f32,
}

struct MinStd {
    state: u32,
}

impl MinStd {
    fn new(seed: u32) -> Self {
        Self {
            state: seed.max(1) % 2_147_483_647,
        }
    }

    fn next(&mut self) -> u32 {
        self.state = ((self.state as u64 * 48_271) % 2_147_483_647) as u32;
        self.state
    }

    fn uniform(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            0
        } else {
            self.next() % bound
        }
    }
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, time: f32) -> f32 {
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let mut x = time;
    for _ in 1..14 {
        let z = x * (cx + x * (bx + x * ax)) - time;
        if z.abs() < 1e-3 {
            break;
        }
        x -= z / (cx + x * (2.0 * bx + 3.0 * ax * x));
    }
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;
    x * (cy + x * (by + x * ay))
}

fn interpolate(curve: Curve, t: f32) -> f32 {
    match curve {
        Curve::Standard => cubic_bezier(0.25, 0.1, 0.25, 1.0, t),
        Curve::EaseOut => cubic_bezier(0.0, 0.0, 0.58, 1.0, t),
        Curve::EaseOutQuint => cubic_bezier(0.23, 1.0, 0.32, 1.0, t),
        Curve::Overshoot => {
            const TENSION: f32 = 2.0;
            let t = t - 1.0;
            t * t * ((TENSION + 1.0) * t + TENSION) + 1.0
        }
        Curve::Linear | Curve::Wobble => t,
    }
}

pub struct IconMotion {
    values: [f32; 3],
    tracks: [Track; 8],
    track_count: usize,
    set_time: f32,
    set_running: bool,
    back_from: [f32; 3],
    back_time: f32,
    back_running: bool,
    idle_in: f32,
    deck: [i32; DECK_SIZE],
    deck_next: usize,
    rng: MinStd,
}

impl IconMotion {
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(1);
        let mut motion = Self {
            values: [0.0; 3],
            tracks: [Track {
                channel: Channel::X,
                curve: Curve::Linear,
                from: 0.0,
                to: 0.0,
                delay: 0.0,
                duration: 0.0,
            }; 8],
            track_count: 0,
            set_time: 0.0,
            set_running: false,
            back_from: [0.0; 3],
            back_time: 0.0,
            back_running: false,
            idle_in: IDLE_DELAY_SECONDS,
            deck: [0, 1, 2, 3, 4],
            deck_next: 0,
            rng: MinStd::new(seed),
        };
        motion.shuffle();
        motion
    }

    pub fn angles(&self) -> (f32, f32, f32) {
        (self.values[0], self.values[1], self.values[2])
    }

    pub fn press(&mut self) {
        self.cancel();
        self.idle_in = -1.0;
    }

    pub fn drag(&mut self, dx: f32, dy: f32) {
        self.values[0] += dx * YAW_PER_PIXEL;
        self.values[1] += dy * PITCH_PER_PIXEL;
    }

    pub fn release(&mut self) {
        self.start_back();
    }

    pub fn tap(&mut self, x: f32, y: f32) {
        let to_x = (40.0 + self.random(30) as f32) * x;
        let to_y = (40.0 + self.random(30) as f32) * y;
        self.cancel();
        if self.values[0].abs() > 10.0 {
            self.start_back();
            return;
        }
        self.idle_in = -1.0;
        self.add(
            Channel::X,
            self.values[0],
            to_x,
            0.0,
            0.22,
            Curve::EaseOutQuint,
        );
        self.add(Channel::X, to_x, 0.0, 0.22, 0.6, Curve::Overshoot);
        self.add(
            Channel::Y,
            self.values[1],
            to_y,
            0.0,
            0.22,
            Curve::EaseOutQuint,
        );
        self.add(Channel::Y, to_y, 0.0, 0.22, 0.6, Curve::Overshoot);
        self.play();
    }

    pub fn advance(&mut self, step: f32) {
        if self.idle_in >= 0.0 {
            self.idle_in -= step;
            if self.idle_in < 0.0 {
                if self.set_running || self.back_running {
                    self.schedule_idle();
                } else {
                    self.start_idle();
                }
            }
        }

        if self.back_running {
            self.back_time += step;
            let t = (self.back_time / 0.6).min(1.0);
            let remaining = 1.0 - interpolate(Curve::Overshoot, t);
            for i in 0..3 {
                self.values[i] = self.back_from[i] * remaining;
            }
            if t >= 1.0 {
                self.back_running = false;
            }
        }

        if self.set_running {
            self.set_time += step;
            let mut done = true;
            for i in 0..self.track_count {
                let track = self.tracks[i];
                if self.set_time < track.delay + track.duration {
                    done = false;
                }
                if self.set_time < track.delay {
                    continue;
                }
                let t = ((self.set_time - track.delay) / track.duration).min(1.0);
                if track.curve == Curve::Wobble {
                    let segments = (WOBBLE_KEYS.len() - 1) as f32;
                    let position = t * segments;
                    let k = (position as usize).min(WOBBLE_KEYS.len() - 2);
                    self.values[track.channel.index()] = WOBBLE_KEYS[k]
                        + (WOBBLE_KEYS[k + 1] - WOBBLE_KEYS[k]) * (position - k as f32);
                } else {
                    let eased = interpolate(track.curve, t);
                    self.values[track.channel.index()] =
                        track.from + (track.to - track.from) * eased;
                }
            }
            if done {
                self.values[0] = 0.0;
                self.set_running = false;
                self.track_count = 0;
                self.schedule_idle();
            }
        }

        if self.idle_in < -1.0 {
            self.idle_in = -1.0;
        }
    }

    fn add(
        &mut self,
        channel: Channel,
        from: f32,
        to: f32,
        delay: f32,
        duration: f32,
        curve: Curve,
    ) {
        if self.track_count < self.tracks.len() {
            self.tracks[self.track_count] = Track {
                channel,
                curve,
                from,
                to,
                delay,
                duration,
            };
            self.track_count += 1;
        }
    }

    fn play(&mut self) {
        self.set_time = 0.0;
        self.set_running = true;
    }

    fn cancel(&mut self) {
        self.back_running = false;
        self.set_running = false;
        self.track_count = 0;
    }

    fn start_back(&mut self) {
        self.cancel();
        self.back_from = self.values;
        self.back_time = 0.0;
        self.back_running = true;
        self.schedule_idle();
    }

    fn schedule_idle(&mut self) {
        self.idle_in = IDLE_DELAY_SECONDS;
    }

    fn start_idle(&mut self) {
        let trick = self.deck[self.deck_next];
        self.deck_next += 1;
        if self.deck_next >= DECK_SIZE {
            self.shuffle();
            self.deck_next = 0;
        }
        match trick {
            0 => self.pull(),
            1 => self.slow_flip(),
            2 => self.sleep(),
            _ => self.flip(),
        }
    }

    fn pull(&mut self) {
        let variant = self.random(4) as i32;
        if variant == 0 {
            self.add(
                Channel::Y,
                self.values[1],
                48.0,
                0.0,
                2.3,
                Curve::EaseOutQuint,
            );
            self.add(Channel::Y, 48.0, 0.0, 2.3, 0.5, Curve::Overshoot);
        } else {
            let turn = 485.0f32;
            let to = if variant == 2 { -turn } else { turn };
            self.add(
                Channel::X,
                self.values[1],
                to,
                0.0,
                3.0,
                Curve::EaseOutQuint,
            );
            self.add(Channel::X, to, 0.0, 3.0, 1.0, Curve::Overshoot);
        }
        self.play();
    }

    fn slow_flip(&mut self) {
        self.add(Channel::X, self.values[0], 360.0, 0.0, 8.0, Curve::Standard);
        self.play();
    }

    fn flip(&mut self) {
        self.add(Channel::X, self.values[0], 180.0, 0.0, 0.6, Curve::Standard);
        self.add(Channel::X, 180.0, 360.0, 2.0, 0.6, Curve::Standard);
        self.play();
    }

    fn sleep(&mut self) {
        self.add(Channel::X, self.values[0], 184.0, 0.0, 0.6, Curve::EaseOut);
        self.add(Channel::Y, self.values[1], 50.0, 0.0, 0.6, Curve::EaseOut);
        self.add(Channel::X2, 0.0, 0.0, 0.0, 10.0, Curve::Wobble);
        self.add(Channel::X, 180.0, 0.0, 10.0, 0.8, Curve::Overshoot);
        self.add(Channel::Y, 60.0, 0.0, 10.0, 0.8, Curve::Overshoot);
        self.play();
    }

    fn random(&mut self, bound: u32) -> u32 {
        self.rng.uniform(bound)
    }

    fn shuffle(&mut self) {
        for i in (1..DECK_SIZE).rev() {
            let j = self.random(i as u32 + 1) as usize;
            self.deck.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn motion_with_seed(seed: u32) -> IconMotion {
        let mut motion = IconMotion::new();
        motion.rng = MinStd::new(seed);
        motion
    }

    #[test]
    fn drag_and_release_return_to_front() {
        let mut motion = motion_with_seed(1);
        motion.press();
        motion.drag(20.0, 10.0);
        assert_eq!(motion.angles(), (30.0, 1.5, 0.0));
        motion.release();
        motion.advance(0.3);
        assert!(motion.angles().0.abs() < 30.0);
        motion.advance(0.4);
        assert_eq!(motion.angles(), (0.0, 0.0, 0.0));
    }

    #[test]
    fn tap_uses_pointer_direction_and_settles() {
        let mut motion = motion_with_seed(1);
        motion.tap(-1.0, 1.0);
        motion.advance(0.1);
        assert!(motion.angles().0 < 0.0);
        assert!(motion.angles().1 > 0.0);
        motion.advance(0.8);
        assert_eq!(motion.angles(), (0.0, 0.0, 0.0));
    }

    #[test]
    fn idle_starts_after_two_seconds() {
        let mut motion = motion_with_seed(1);
        motion.advance(1.9);
        assert_eq!(motion.angles(), (0.0, 0.0, 0.0));
        motion.advance(0.2);
        assert_ne!(motion.angles(), (0.0, 0.0, 0.0));
    }
}
