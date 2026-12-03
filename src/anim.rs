use std::collections::HashMap;
use std::time::Instant;

/// 弹簧预设：状态变化控制在 120–300ms，带轻微回弹
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpringPreset {
    /// 约 140ms，快速响应（按下态、颜色过渡）
    Fast,
    /// 约 220ms，标准回弹（按钮松开、开关拨动、旋钮旋转）
    Bounce,
    /// 约 280ms，柔和回弹（侧边栏收展、分段滑块、卡片切换、面板弹出）
    Soft,
}

impl SpringPreset {
    fn params(self) -> (f32, f32) {
        // (omega_n 角频率, zeta 阻尼比 < 1.0 以产生轻微回弹)
        match self {
            SpringPreset::Fast => (46.0, 0.72),
            SpringPreset::Bounce => (32.0, 0.66),
            SpringPreset::Soft => (27.0, 0.68),
        }
    }

    fn duration(self) -> f32 {
        match self {
            SpringPreset::Fast => 0.140,
            SpringPreset::Bounce => 0.220,
            SpringPreset::Soft => 0.275,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SpringValue {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    pub preset: SpringPreset,
    elapsed: f32,
}

impl SpringValue {
    pub fn new(initial: f32, preset: SpringPreset) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            preset,
            elapsed: 0.0,
        }
    }

    pub fn set_target(&mut self, target: f32, preset: SpringPreset) {
        self.target = target;
        self.preset = preset;
        self.elapsed = 0.0;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.0015 && self.velocity.abs() < 0.01
    }

    /// 二阶欠阻尼弹簧积分（半隐式欧拉分步，稳定无发散），返回是否仍在运动
    pub fn step(&mut self, dt: f32) -> bool {
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        self.elapsed += dt.max(0.0);
        let dt = dt.clamp(0.0, 0.05);
        let steps = ((dt / 0.004).ceil() as usize).max(1);
        let sub_dt = dt / steps as f32;
        let (omega, zeta) = self.preset.params();
        let k = omega * omega;
        let c = 2.0 * zeta * omega;
        for _ in 0..steps {
            let disp = self.value - self.target;
            let accel = -k * disp - c * self.velocity;
            self.velocity += accel * sub_dt;
            self.value += self.velocity * sub_dt;
        }
        if self.is_settled() || self.elapsed >= self.preset.duration() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

/// 统一管理所有 UI 控件弹簧与平滑滚动状态；无活动动画时不触发重绘定时器（零空闲占用）
pub struct Animator {
    springs: HashMap<u64, SpringValue>,
    last_tick: Option<Instant>,
}

impl Default for Animator {
    fn default() -> Self {
        Self {
            springs: HashMap::new(),
            last_tick: None,
        }
    }
}

impl Animator {
    pub fn get(&self, id: u64, default: f32) -> f32 {
        self.springs.get(&id).map(|s| s.value).unwrap_or(default)
    }

    pub fn target_of(&self, id: u64, default: f32) -> f32 {
        self.springs.get(&id).map(|s| s.target).unwrap_or(default)
    }

    /// 设置目标值；若首次创建且 target == initial，则直接静止，不无故启动动画
    pub fn animate(&mut self, id: u64, initial: f32, target: f32, preset: SpringPreset) -> f32 {
        let entry = self
            .springs
            .entry(id)
            .or_insert_with(|| SpringValue::new(initial, preset));
        if (entry.target - target).abs() > 0.0005 {
            entry.set_target(target, preset);
        }
        entry.value
    }

    /// 从指定起点触发一次弹簧弹入（如指示灯点亮 scale 0.4 -> 1.0、面板弹出、卡片滑动）
    pub fn impulse(&mut self, id: u64, from: f32, to: f32, preset: SpringPreset) {
        let mut sv = SpringValue::new(from, preset);
        sv.set_target(to, preset);
        self.springs.insert(id, sv);
    }

    pub fn snap(&mut self, id: u64, value: f32, preset: SpringPreset) {
        let entry = self
            .springs
            .entry(id)
            .or_insert_with(|| SpringValue::new(value, preset));
        entry.snap(value);
    }

    pub fn has_active(&self) -> bool {
        self.springs.values().any(|s| !s.is_settled())
    }

    /// 推进一帧，返回是否仍有未静止的动画
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|prev| now.duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / 60.0);
        self.last_tick = Some(now);

        let mut any_active = false;
        for s in self.springs.values_mut() {
            if s.step(dt) {
                any_active = true;
            }
        }
        if !any_active {
            self.last_tick = None;
        }
        any_active
    }

    pub fn reset_clock(&mut self) {
        self.last_tick = None;
    }
}

/// 组合稳定的 64 位动画键
#[inline]
pub const fn anim_id(namespace: u32, index: u32) -> u64 {
    ((namespace as u64) << 32) | (index as u64)
}
