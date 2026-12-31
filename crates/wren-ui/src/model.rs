//! What the firmware tells the screen. Plain data: the firmware fills it in
//! and hands it to [`Ui::set_model`](crate::Ui::set_model) when it changes,
//! or in two parts: [`Status`] on every change and [`Names`] when the
//! configuration does.

/// Computers a dongle can type to: USB, then the four Bluetooth profiles.
pub const HOSTS: usize = 5;
/// Layers a keymap can have.
pub const LAYERS: usize = 8;

/// A computer's name as shown on screen, printable ASCII.
pub type HostName = heapless::String<10>;
/// A layer's name as shown on screen, printable ASCII.
pub type LayerName = heapless::String<6>;

/// One half of the keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Side {
    /// The left half.
    Left,
    /// The right half.
    Right,
}

/// Whether a half can be heard, and how full it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Half {
    /// Not heard since the dongle started.
    #[default]
    Searching,
    /// Connected. `None` while the level is unknown, for example on USB power.
    Linked(Option<u8>),
    /// It was connected and dropped out.
    Lost,
    /// It was put to sleep on purpose; a key wakes it.
    Asleep,
}

/// What a battery icon should show for a [`Half`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Battery {
    /// A healthy level in percent.
    Ok(u8),
    /// Low enough to charge soon, in percent.
    Low(u8),
    /// Connected with no level to show.
    Unknown,
    /// No connection.
    Lost,
}

impl Battery {
    /// At or below this many percent a half counts as low.
    pub const LOW: u8 = 15;
}

impl Half {
    /// The level to draw for this half.
    pub const fn battery(self) -> Battery {
        match self {
            Self::Linked(Some(p)) if p <= Battery::LOW => Battery::Low(p),
            Self::Linked(Some(p)) => Battery::Ok(if p > 100 { 100 } else { p }),
            Self::Linked(None) | Self::Asleep => Battery::Unknown,
            Self::Searching | Self::Lost => Battery::Lost,
        }
    }
}

/// State of the link to one computer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum HostLink {
    /// No computer is paired in this place.
    #[default]
    Empty,
    /// Waiting for a new computer to pair.
    Pairing,
    /// Paired, not connected and not trying.
    Away,
    /// Paired and trying to connect.
    Connecting,
    /// Ready for typing.
    Ready,
}

/// One computer.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Host {
    /// The name given in the configurator; may be empty.
    pub name: HostName,
    /// How the link is doing.
    pub link: HostLink,
}

/// Held modifiers, left and right combined.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Mods {
    /// Control.
    pub ctrl: bool,
    /// Shift.
    pub shift: bool,
    /// Alt or Option.
    pub alt: bool,
    /// Command, Windows or Super.
    pub gui: bool,
}

/// Everything a screen can show.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Model {
    /// The highest active layer.
    pub layer: u8,
    /// The layer locked from the screen; 0 for none.
    pub locked: u8,
    /// How many layers the keymap uses, 1 to [`LAYERS`].
    pub layer_count: u8,
    /// Layer names; an empty name is shown as its number.
    pub layer_names: [LayerName; LAYERS],
    /// The computers: USB, then Bluetooth 1 to 4.
    pub hosts: [Host; HOSTS],
    /// Index into `hosts` of the one being typed to.
    pub host: u8,
    /// Left, then right.
    pub halves: [Half; 2],
    /// Held keys, bit `n` for key position `n` of the 42-key layout.
    pub keys: u64,
    /// Held modifiers.
    pub mods: Mods,
    /// The computer the dongle is plugged into is asleep.
    pub suspended: bool,
}

impl Default for Model {
    fn default() -> Self {
        let name = |s: &str| s.try_into().unwrap_or_default();
        let mut hosts: [Host; HOSTS] = Default::default();
        hosts[0] = Host {
            name: name("Desktop"),
            link: HostLink::Ready,
        };
        let mut layer_names: [LayerName; LAYERS] = Default::default();
        for (slot, text) in layer_names.iter_mut().zip(["Base", "Nav", "Num", "Sys"]) {
            *slot = text.try_into().unwrap_or_default();
        }
        Self {
            layer: 0,
            locked: 0,
            layer_count: 3,
            layer_names,
            hosts,
            host: 0,
            halves: [Half::Searching; 2],
            keys: 0,
            mods: Mods::default(),
            suspended: false,
        }
    }
}

impl Model {
    /// The layer's name, or `L3` style if it has none.
    pub fn layer_name(&self, layer: u8) -> LayerName {
        match self.layer_names.get(usize::from(layer)) {
            Some(name) if !name.is_empty() => name.clone(),
            _ => numbered("L", layer),
        }
    }
    /// The computer's name, or its connector if it has none.
    pub fn host_name(&self, host: u8) -> HostName {
        match self.hosts.get(usize::from(host)) {
            Some(h) if !h.name.is_empty() => h.name.clone(),
            _ => Self::route(host).try_into().unwrap_or_default(),
        }
    }
    /// How a computer is reached: `USB`, `BT1` to `BT4`.
    pub const fn route(host: u8) -> &'static str {
        ["USB", "BT1", "BT2", "BT3", "BT4"][if host < HOSTS as u8 { host as usize } else { 0 }]
    }
    /// The state of the computer being typed to.
    pub fn link(&self) -> HostLink {
        self.hosts
            .get(usize::from(self.host))
            .map_or(HostLink::Empty, |h| h.link)
    }
    /// The next (`1`) or previous (`-1`) computer that is set up.
    pub fn neighbour(&self, step: i8) -> u8 {
        neighbour(&self.links(), self.host, step)
    }
    /// The link of every computer.
    pub fn links(&self) -> [HostLink; HOSTS] {
        self.hosts.each_ref().map(|h| h.link)
    }
    /// Everything but the names.
    pub fn status(&self) -> Status {
        Status {
            layer: self.layer,
            locked: self.locked,
            layer_count: self.layer_count,
            links: self.links(),
            host: self.host,
            halves: self.halves,
            keys: self.keys,
            mods: self.mods,
            suspended: self.suspended,
        }
    }
    /// The names alone.
    pub fn names(&self) -> Names {
        Names {
            layers: self.layer_names.clone(),
            hosts: self.hosts.each_ref().map(|h| h.name.clone()),
        }
    }
    pub(crate) fn set_status(&mut self, s: &Status) {
        self.layer = s.layer;
        self.locked = s.locked;
        self.layer_count = s.layer_count;
        for (host, link) in self.hosts.iter_mut().zip(s.links) {
            host.link = link;
        }
        self.host = s.host;
        self.halves = s.halves;
        self.keys = s.keys;
        self.mods = s.mods;
        self.suspended = s.suspended;
    }
    pub(crate) fn set_names(&mut self, names: &Names) {
        self.layer_names.clone_from(&names.layers);
        for (host, name) in self.hosts.iter_mut().zip(&names.hosts) {
            host.name.clone_from(name);
        }
    }
}

/// The part of a [`Model`] that changes as the keyboard is used: small, and
/// cheap to send on every key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Status {
    /// See [`Model::layer`].
    pub layer: u8,
    /// See [`Model::locked`].
    pub locked: u8,
    /// See [`Model::layer_count`].
    pub layer_count: u8,
    /// The link of each of [`Model::hosts`].
    pub links: [HostLink; HOSTS],
    /// See [`Model::host`].
    pub host: u8,
    /// See [`Model::halves`].
    pub halves: [Half; 2],
    /// See [`Model::keys`].
    pub keys: u64,
    /// See [`Model::mods`].
    pub mods: Mods,
    /// See [`Model::suspended`].
    pub suspended: bool,
}

impl Default for Status {
    fn default() -> Self {
        Model::default().status()
    }
}

/// The part of a [`Model`] that changes only with the configuration.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Names {
    /// See [`Model::layer_names`].
    pub layers: [LayerName; LAYERS],
    /// The name of each of [`Model::hosts`].
    pub hosts: [HostName; HOSTS],
}

impl Default for Names {
    fn default() -> Self {
        Model::default().names()
    }
}

/// The next (`1`) or previous (`-1`) computer after `host` that is set up.
pub(crate) fn neighbour(links: &[HostLink; HOSTS], host: u8, step: i8) -> u8 {
    let n = HOSTS as i8;
    let mut i = host.min(n as u8 - 1) as i8;
    for _ in 0..n {
        i = (i + step).rem_euclid(n);
        if i == 0 || !matches!(links[i as usize], HostLink::Empty | HostLink::Pairing) {
            return i as u8;
        }
    }
    host
}

fn numbered<const N: usize>(prefix: &str, n: u8) -> heapless::String<N> {
    let mut s = heapless::String::new();
    let _ = s.push_str(prefix);
    let _ = s.push(char::from(b'0' + n % 10));
    s
}
