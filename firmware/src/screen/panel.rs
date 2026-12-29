//! Write-only ST7789V2 on SPIM3. The panel cannot hold the bus clock.

use core::mem::MaybeUninit;
use embassy_futures::{join::join, yield_now};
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
use embassy_time::Timer;
use wren_ui::{
    Rect, Ui,
    panel::{self, MADCTL, STRIP_PIXELS},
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
    &[0xb2, 0x0b, 0x0b, 0x00, 0x33, 0x35],
    &[0xb7, 0x11],
    &[0xbb, 0x35],
    &[0xc0, 0x2c],
    &[0xc2, 0x01],
    &[0xc3, 0x0d],
    &[0xc4, 0x20],
    &[0xc6, 0x13],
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

// Anomaly 198: while EasyDMA reads one bank, the CPU must not touch
// anything in it, even a length or command. Keep metadata on the task.
#[repr(C, align(8192))]
pub(super) struct Bank {
    command: [u8; 16],
    pixels: [u8; STRIP_PIXELS * 2],
}

impl Bank {
    /// # Safety
    /// Call only once per boot, before starting SPIM3.
    pub(super) unsafe fn take() -> &'static mut [Bank; 2] {
        // SAFETY: the linker reserves exactly RAM0 and RAM1 (xiao_ble.x).
        #[unsafe(link_section = ".spim3")]
        static mut BANKS: MaybeUninit<[Bank; 2]> = MaybeUninit::uninit();
        // SAFETY: the caller guarantees unique ownership.
        // The NOLOAD section needs explicit initialization; all fields are bytes.
        unsafe {
            let ptr = (&raw mut BANKS).cast::<[Bank; 2]>();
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
        self.spi.write_from_ram(&cmd[..1]).await?;
        self.dc.set_high();
        if cmd.len() > 1 {
            self.spi.write_from_ram(&cmd[1..]).await?;
        }
        if pixels != 0 {
            self.spi.write_from_ram(&bank.pixels[..pixels]).await?;
        }
        self.cs.set_high();
        Ok(())
    }

    async fn send(&mut self, bank: &mut Bank, area: Rect, len: usize) -> Result<(), Error> {
        let w = panel::window(area);
        self.write(bank, &w[..5], 0).await?;
        self.write(bank, &w[5..10], 0).await?;
        self.write(bank, &w[10..], len).await
    }

    pub(super) async fn init(&mut self, bank: &mut Bank) -> Result<(), Error> {
        Timer::after_millis(100).await;
        self.rst.set_high();
        Timer::after_millis(120).await;
        for cmd in INIT {
            self.write(bank, cmd, 0).await?;
        }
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
        banks: &mut [Bank; 2],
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

        let [mut a, mut b] = banks.each_mut();
        if let Some(mut area) = ui.next_area(STRIP_PIXELS) {
            let mut n = panel::paint(ui, area, &mut a.pixels, yield_now).await;
            loop {
                // Finish every frame, whatever is typed meanwhile, or fast
                // layer changes leave parts of several pictures on screen.
                // The next frame shows the newest state and skips the rest.
                // Only shutdown stops early, and never the first frame,
                // which clears all of GRAM with the backlight off.
                if self.awake && STOP.signaled() {
                    self.send(a, area, n).await?;
                    break;
                }
                let Some(next) = ui.next_area(STRIP_PIXELS) else {
                    self.send(a, area, n).await?;
                    break;
                };
                let (sent, len) = join(
                    self.send(a, area, n),
                    panel::paint(ui, next, &mut b.pixels, yield_now),
                )
                .await;
                sent?;
                core::mem::swap(&mut a, &mut b);
                area = next;
                n = len;
            }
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
