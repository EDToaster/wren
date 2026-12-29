//! ST7789V2 on SPIM3, written only, except for a few registers read back
//! over the same data wire. The panel cannot hold the bus clock.

use core::{convert::Infallible, future::pending, mem::MaybeUninit, pin::pin, task::Poll};
use embassy_futures::{
    poll_once,
    select::{Either, select},
    yield_now,
};
use embassy_nrf::{
    Peri,
    gpio::{Level, Output, OutputDrive},
    interrupt::{
        Priority,
        typelevel::{Interrupt as _, SPIM3},
    },
    pac,
    peripherals::*,
    pwm::{DutyCycle, SimpleConfig, SimplePwm},
    spim::{self, Spim},
};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, zerocopy_channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use wren_ui::{
    Color, Rect, Ui,
    panel::{self, MADCTL, STRIP_PIXELS},
    refresh::{self, Repaint},
};

use super::{Irqs, STOP, WAKE, wait_stopped};

fn disable_pwm() {
    if !wait_stopped(|| pac::PWM1.events_stopped().read() != 0) {
        // Never enter System OFF with an unconfirmed DMA stop.
        crate::board::corne::sys_reset();
    }
    pac::PWM1.enable().write(|w| w.set_enable(false));
}

/// The display bus failed. The caller must not leave the backlight on.
pub(super) struct Error;

impl From<spim::Error> for Error {
    fn from(_: spim::Error) -> Self {
        Self
    }
}

fn spi_enabled() -> bool {
    pac::SPIM3.enable().read().enable() == pac::spim::vals::Enable::Enabled
}

pub(super) fn stop() {
    let spi = pac::SPIM3;
    if spi_enabled() {
        spi.events_stopped().write_value(0);
        spi.tasks_stop().write_value(1);
        if !wait_stopped(|| spi.events_stopped().read() != 0) {
            crate::board::corne::sys_reset();
        }
        spi.enable()
            .write(|w| w.set_enable(pac::spim::vals::Enable::Disabled));
    }
    if pac::PWM1.enable().read().enable() {
        pac::PWM1.tasks_stop().write_value(1);
        disable_pwm();
    }
}

// Waveshare 1.69inch Touch LCD Pico demo, LCD_1in69.c, InitReg.
// Keep the module-specific voltage, porch and gamma settings, but use
// landscape MADCTL throughout. DISPON follows the first complete frame.
const INIT: &[&[u8]] = &[
    &[0x36, MADCTL],
    &[0x3a, 0x05],
    // Pixels low byte first, as the CPU stores them.
    &[0xb0, 0x00, 0xf8],
    &[0xb2, 0x0b, 0x0b, 0x00, 0x33, 0x35],
    &[0xb7, 0x11],
    &[0xbb, 0x35],
    &[0xc0, 0x2c],
    &[0xc2, 0x01],
    &[0xc3, 0x0d],
    &[0xc4, 0x20],
    // 47 refreshes a second, not 57, so that a change of layer is written
    // before the next refresh catches up with it. See wren_ui::refresh.
    &[0xc6, 0x1a],
    &[0xd0, 0xa4, 0xa1],
    &[0xd6, 0xa1],
    &[
        0xe0, 0xf0, 0x06, 0x0b, 0x0a, 0x09, 0x26, 0x29, 0x33, 0x41, 0x18, 0x16, 0x15, 0x29, 0x2d,
    ],
    &[
        0xe1, 0xf0, 0x04, 0x08, 0x08, 0x07, 0x03, 0x28, 0x32, 0x40, 0x3b, 0x19, 0x18, 0x2a, 0x2e,
    ],
    &[0xe4, 0x25, 0x00, 0x00],
    &[0x21], // inversion on
];

/// One is sent, one waits, one is painted.
pub(super) const BANKS: usize = 3;

// Anomaly 198: while EasyDMA reads one bank, the CPU must not touch
// anything in it, even an area or command. Copy those out first.
#[repr(C, align(8192))]
pub(super) struct Bank {
    /// Where the pixels go; nothing after the last strip of a frame.
    area: Option<Rect>,
    command: [u8; 16],
    pixels: [Color; STRIP_PIXELS],
}

impl Bank {
    fn sent(&self, pixels: usize) -> &[u8] {
        let pixels = &self.pixels[..pixels];
        // SAFETY: Color is a transparent u16, so any of its bytes can be read.
        unsafe { core::slice::from_raw_parts(pixels.as_ptr().cast(), size_of_val(pixels)) }
    }

    /// # Safety
    /// Call only once per boot, before starting SPIM3.
    pub(super) unsafe fn take() -> &'static mut [Bank; BANKS] {
        // SAFETY: the linker reserves exactly RAM0 to RAM2 (xiao_ble.x).
        #[unsafe(link_section = ".spim3")]
        static mut ALL: MaybeUninit<[Bank; BANKS]> = MaybeUninit::uninit();
        // SAFETY: the caller guarantees unique ownership.
        // The NOLOAD section needs explicit initialization. Zero is a value of every field.
        unsafe {
            let ptr = (&raw mut ALL).cast::<[Bank; BANKS]>();
            ptr.write_bytes(0, 1);
            &mut *ptr
        }
    }
}

pub(crate) struct Panel {
    spi: Spim<'static>,
    cs: Output<'static>,
    dc: Output<'static>,
    rst: Output<'static>,
    pwm: SimplePwm<'static>,
    light: u8,
    awake: bool,
    /// Whether the panel answers reads, so that we can follow its refresh.
    readable: bool,
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        spi: Peri<'static, SPI3>,
        clk: Peri<'static, P0_05>,
        din: Peri<'static, P0_04>,
        cs: Peri<'static, P1_14>,
        dc: Peri<'static, P1_12>,
        rst: Peri<'static, P0_29>,
        pwm: Peri<'static, PWM1>,
        bl: Peri<'static, P1_11>,
    ) -> Self {
        SPIM3::set_priority(Priority::P7);
        let mut config = spim::Config::default();
        config.frequency = spim::Frequency::M32;
        // 16 MHz / 16 / 1000 = 1 kHz; idle low, no PWM interrupt or PPI.
        let pwm = SimplePwm::new_1ch(pwm, bl, &SimpleConfig::default());
        pwm.disable();
        Self {
            cs: Output::new(cs, Level::High, OutputDrive::Standard),
            dc: Output::new(dc, Level::Low, OutputDrive::Standard),
            rst: Output::new(rst, Level::Low, OutputDrive::Standard),
            spi: Spim::new_txonly(spi, Irqs, clk, din, config),
            pwm,
            light: 0,
            awake: false,
            readable: false,
        }
    }

    async fn light(&mut self, percent: u8) {
        if self.light == percent {
            return;
        }
        // STOP takes effect at the period boundary. Yield to the keyboard
        // instead of spinning here or in SimplePwm::set_duty.
        if self.pwm.is_enabled() {
            pac::PWM1.tasks_stop().write_value(1);
            Timer::after_millis(1).await;
            disable_pwm();
        }
        if percent != 0 {
            pac::PWM1.events_stopped().write_value(0);
            self.pwm.enable();
            self.pwm
                .set_duty(0, DutyCycle::inverted(u16::from(percent) * 10));
        }
        self.light = percent;
    }

    async fn write(&mut self, bank: &mut Bank, bytes: &[u8], pixels: usize) -> Result<(), Error> {
        bank.command[..bytes.len()].copy_from_slice(bytes);
        // SPIM3 can switch itself off. On an nRF52840 (AAD0), ENABLE read 0
        // about 0.1 ms after the first Bluetooth scan ended, 50 ms into boot.
        // A watchpoint over the whole register block saw no CPU write, and no
        // published anomaly matches. The other registers keep their values.
        // A disabled SPIM3 still reports END, so the panel stays black with
        // no error. Check on both sides of each command and send it again.
        for _ in 0..3 {
            if !spi_enabled() {
                pac::SPIM3
                    .enable()
                    .write(|w| w.set_enable(pac::spim::vals::Enable::Enabled));
            }
            self.transfer(bank, bytes.len(), pixels).await?;
            if spi_enabled() {
                return Ok(());
            }
        }
        Err(Error)
    }

    async fn transfer(&mut self, bank: &Bank, len: usize, pixels: usize) -> Result<(), Error> {
        let cmd = &bank.command[..len];
        self.dc.set_low();
        self.cs.set_low();
        self.short(&cmd[..1]).await?;
        self.dc.set_high();
        if cmd.len() > 1 {
            self.short(&cmd[1..]).await?;
        }
        if pixels != 0 {
            self.spi.write_from_ram(bank.sent(pixels)).await?;
        }
        self.cs.set_high();
        Ok(())
    }

    /// Sends a few bytes without letting other work in between: that would
    /// take far longer than the bytes, several times for every strip.
    async fn short(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut sent = pin!(self.spi.write_from_ram(bytes));
        // 15 bytes take 4 us. Never spin for long, should it not finish.
        for _ in 0..200 {
            if let Poll::Ready(done) = poll_once(sent.as_mut()) {
                return Ok(done?);
            }
        }
        Ok(sent.await?)
    }

    /// The first 24 bits the panel answers, first bit highest in 32. Takes
    /// about 25 us.
    ///
    /// The module has one data wire, which SPIM3 cannot read back from, so
    /// the pins are driven by hand here. A read is slow (150 ns a bit at
    /// least) but only needs edges in order: an interrupt may stretch it.
    fn read(&mut self, command: u8) -> u32 {
        use pac::gpio::vals::{Dir, Input};
        const CLK: usize = 5;
        const DIN: usize = 4;
        const HALF_BIT: u32 = 16;
        let gpio = pac::P0;
        let set = |pin: usize, high: bool| {
            if high {
                gpio.outset().write(|w| w.set_pin(pin, true));
            } else {
                gpio.outclr().write(|w| w.set_pin(pin, true));
            }
            cortex_m::asm::delay(HALF_BIT);
        };
        set(CLK, false);
        // Every transfer has ended. Give the pins back to the GPIO.
        pac::SPIM3
            .enable()
            .write(|w| w.set_enable(pac::spim::vals::Enable::Disabled));
        let output = gpio.pin_cnf(DIN).read();
        self.dc.set_low();
        self.cs.set_low();
        for bit in (0..8).rev() {
            set(DIN, command >> bit & 1 != 0);
            set(CLK, true);
            if bit == 0 {
                // The panel drives the wire from the next falling edge.
                gpio.pin_cnf(DIN).write(|w| {
                    w.set_dir(Dir::Input);
                    w.set_input(Input::Connect);
                });
                self.dc.set_high();
            }
            set(CLK, false);
        }
        let mut answer = 0;
        for _ in 0..24 {
            answer = answer << 1 | u32::from(gpio.in_().read().pin(DIN));
            set(CLK, true);
            set(CLK, false);
        }
        self.cs.set_high();
        cortex_m::asm::delay(HALF_BIT);
        gpio.pin_cnf(DIN).write_value(output);
        pac::SPIM3
            .enable()
            .write(|w| w.set_enable(pac::spim::vals::Enable::Enabled));
        answer << 8
    }

    /// Lets the refresh pass the next piece of a repaint.
    async fn follow(&mut self, repaint: &mut Repaint, area: Rect, give_up: Instant) {
        while self.readable && repaint.unsure() && Instant::now() < give_up {
            // A read answers with the line at the time of the read before it.
            self.read(0x45);
            let line = refresh::line(self.read(0x45));
            match repaint.wait(line, area.right()) {
                0 => return,
                lines => {
                    let pause = Duration::from_micros(lines as u64 * refresh::LINE_US);
                    Timer::at(give_up.min(Instant::now() + pause)).await;
                }
            }
        }
    }

    async fn send(&mut self, bank: &mut Bank, area: Rect) -> Result<(), Error> {
        let w = panel::window(area);
        self.write(bank, &w[..5], 0).await?;
        self.write(bank, &w[5..10], 0).await?;
        let pixels = area.w as usize * area.h as usize;
        self.write(bank, &w[10..], pixels).await
    }

    pub(super) async fn init(&mut self, bank: &mut Bank) -> Result<(), Error> {
        Timer::after_millis(100).await;
        self.rst.set_high();
        Timer::after_millis(120).await;
        for cmd in INIT {
            self.write(bank, cmd, 0).await?;
        }
        // Without an answer everything still works, only not in step. The
        // first read may answer for the command before it.
        self.read(0x0b);
        self.readable = (self.read(0x0b) >> 24) as u8 == MADCTL;
        Ok(())
    }

    pub(super) async fn sleep(&mut self, bank: &mut Bank) -> Result<(), Error> {
        self.light(0).await;
        if self.awake {
            self.write(bank, &[0x28], 0).await?;
            self.write(bank, &[0x10], 0).await?;
            Timer::after_millis(120).await;
            self.awake = false;
        }
        Ok(())
    }

    pub(super) async fn draw(
        &mut self,
        ui: &mut Ui,
        banks: &mut [Bank; BANKS],
        brightness: u8,
    ) -> Result<(), Error> {
        if brightness == 0 {
            return self.sleep(&mut banks[0]).await;
        }
        if !self.awake {
            self.write(&mut banks[0], &[0x11], 0).await?;
            Timer::after_millis(120).await;
            ui.invalidate();
        }

        let mut repaint = Repaint::new(ui.pieces(STRIP_PIXELS));
        // Nobody sees the first frame, and a refresh and a half is plenty.
        let give_up = Instant::now() + Duration::from_millis(if self.awake { 30 } else { 0 });
        let awake = self.awake;
        // Painting runs ahead of sending, most of all while sending waits
        // for the refresh, so that sending rarely waits for paint.
        let mut strips = Channel::<NoopRawMutex, _>::new(banks);
        let (mut painted, mut ready) = strips.split();
        let paint = async {
            loop {
                let bank = painted.send().await;
                // Finish every frame, whatever is typed meanwhile, or fast
                // layer changes leave parts of several pictures on screen.
                // The next frame shows the newest state and skips the rest.
                // Only shutdown stops early, and never the first frame,
                // which clears all of GRAM with the backlight off.
                let stop = awake && STOP.signaled();
                bank.area = if stop {
                    None
                } else {
                    ui.next_area(STRIP_PIXELS)
                };
                let Some(area) = bank.area else {
                    painted.send_done();
                    break;
                };
                panel::paint(ui, area, &mut bank.pixels, yield_now).await;
                painted.send_done();
            }
            pending::<Infallible>().await
        };
        let send = async {
            loop {
                let bank = ready.receive().await;
                let Some(area) = bank.area else {
                    return Ok::<_, Error>(());
                };
                self.follow(&mut repaint, area, give_up).await;
                self.send(bank, area).await?;
                ready.receive_done();
            }
        };
        match select(paint, send).await {
            Either::First(never) => match never {},
            Either::Second(sent) => sent?,
        }
        if !self.awake {
            self.write(&mut banks[0], &[0x29], 0).await?;
            self.awake = true;
            WAKE.signal(());
        }
        self.light(brightness).await;
        Ok(())
    }
}
