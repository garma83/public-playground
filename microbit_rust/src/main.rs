#![no_std]
#![no_main]

//! Bomb defuse game.
//!
//! The bomb counts down from 10. Enter the defuse code on the buttons
//! (A = left, B = right) before time runs out to see the heart.
//! One wrong press, or running out of time, and it explodes and the
//! game starts over. After defusing, press any button to play again.

use cortex_m_rt::entry;
use embedded_hal::{delay::DelayNs, digital::InputPin};
use microbit::{
    board::Board,
    display::blocking::Display,
    hal::{
        gpio::Level,
        pwm::{Channel, Instance as PwmInstance, Prescaler, Pwm},
        time::Hertz,
        Timer,
    },
};
use panic_halt as _;

type Frame = [[u8; 5]; 5];

#[derive(Clone, Copy, PartialEq)]
enum Button {
    A, // left
    B, // right
}

/// The defuse code: right, right, left, right, left.
const CODE: [Button; 5] = [Button::B, Button::B, Button::A, Button::B, Button::A];

/// Seconds on the clock at the start.
const START: u32 = 10;
/// Length of one countdown tick in milliseconds (multiple of STEP_MS).
const TICK_MS: u32 = 1000;
/// How often the buttons are checked, in milliseconds.
const STEP_MS: u32 = 10;
/// A button must be released this long before the next press counts
/// (stops one press from being counted twice).
const DEBOUNCE_MS: u32 = 40;

/// 3x5 digit font: each digit is 5 rows of 3 bits (bit 2 = left column).
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b010, 0b010, 0b010], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

/// "10" squeezed into 5 columns: a thin 1, a gap, then a 0.
const TEN: Frame = [
    [1, 0, 1, 1, 1],
    [1, 0, 1, 0, 1],
    [1, 0, 1, 0, 1],
    [1, 0, 1, 0, 1],
    [1, 0, 1, 1, 1],
];

const HEART: Frame = [
    [0, 1, 0, 1, 0],
    [1, 1, 1, 1, 1],
    [1, 1, 1, 1, 1],
    [0, 1, 1, 1, 0],
    [0, 0, 1, 0, 0],
];

const SKULL: Frame = [
    [0, 1, 1, 1, 0],
    [1, 0, 1, 0, 1],
    [1, 1, 1, 1, 1],
    [0, 1, 1, 1, 0],
    [0, 1, 0, 1, 0],
];

const CHECK: Frame = [
    [0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1],
    [0, 0, 0, 1, 0],
    [1, 0, 1, 0, 0],
    [0, 1, 0, 0, 0],
];

/// How long the checkmark shows after a correct press, in milliseconds.
const CHECK_MS: u32 = 250;

const FULL: Frame = [[1; 5]; 5];
const BLANK: Frame = [[0; 5]; 5];

/// Length of the explosion sound in milliseconds.
const BOOM_MS: u32 = 1400;

fn number_frame(n: u32) -> Frame {
    if n >= 10 {
        return TEN;
    }
    let mut f = [[0u8; 5]; 5];
    for (y, bits) in DIGITS[n as usize].iter().enumerate() {
        for x in 0..3 {
            f[y][x + 1] = (bits >> (2 - x)) & 1;
        }
    }
    f
}

fn tone<T: PwmInstance>(speaker: &Pwm<T>, hz: u32) {
    speaker.set_period(Hertz(hz));
    speaker.set_duty_on_common(speaker.max_duty() / 2);
    speaker.enable();
}

fn pressed(a: &mut impl InputPin, b: &mut impl InputPin) -> Option<Button> {
    // Buttons read low when pressed.
    if a.is_low().unwrap() {
        Some(Button::A)
    } else if b.is_low().unwrap() {
        Some(Button::B)
    } else {
        None
    }
}

/// Keep showing `frame` until no button is held.
fn wait_release(
    display: &mut Display,
    timer: &mut impl DelayNs,
    a: &mut impl InputPin,
    b: &mut impl InputPin,
    frame: Frame,
) {
    while pressed(a, b).is_some() {
        display.show(timer, frame, STEP_MS);
    }
}

#[entry]
fn main() -> ! {
    let board = Board::take().unwrap();
    let mut timer = Timer::new(board.TIMER0);
    let mut display = Display::new(board.display_pins);
    let mut a = board.buttons.button_a;
    let mut b = board.buttons.button_b;

    // Built-in speaker, driven by PWM (hardware keeps the tone going
    // while the display code runs).
    let speaker = Pwm::new(board.PWM0);
    speaker.set_output_pin(
        Channel::C0,
        board.speaker_pin.into_push_pull_output(Level::Low).degrade(),
    );
    // Run the PWM at 1 MHz instead of 16 MHz. At 16 MHz the lowest
    // possible pitch is ~490 Hz; at 1 MHz it goes down to ~31 Hz.
    speaker.set_prescaler(Prescaler::Div16);

    loop {
        // Short blank pause before each round.
        wait_release(&mut display, &mut timer, &mut a, &mut b, BLANK);
        display.clear();
        timer.delay_ms(500);

        let total = START * TICK_MS;
        let mut elapsed = 0;
        let mut step = 0; // how many code presses are correct so far
        let mut defused = false;
        let mut wrong_code = false;
        let mut check_until = 0; // show the checkmark until this time
        let mut sound_until = 0; // elapsed time at which to stop the speaker
        let mut was_pressed = false;
        let mut released_ms = DEBOUNCE_MS;

        while elapsed < total {
            let n = (total - elapsed + TICK_MS - 1) / TICK_MS; // seconds left

            // Tick beep at the start of every second; higher for the last 3.
            if elapsed % TICK_MS == 0 {
                tone(&speaker, if n <= 3 { 1800 } else { 1200 });
                sound_until = elapsed + 60;
            }

            // Briefly show a checkmark after a correct press; the clock
            // keeps running underneath.
            let frame = if elapsed < check_until {
                CHECK
            } else {
                number_frame(n)
            };
            display.show(&mut timer, frame, STEP_MS);
            elapsed += STEP_MS;

            if elapsed >= sound_until {
                speaker.disable();
            }

            // React to a new press (not a held button).
            let now = pressed(&mut a, &mut b);
            if let Some(btn) = now {
                if !was_pressed && released_ms >= DEBOUNCE_MS {
                    if btn != CODE[step] {
                        wrong_code = true;
                        break; // wrong button: boom
                    }
                    step += 1;
                    if step == CODE.len() {
                        defused = true;
                        break;
                    }
                    // Short chirp so the player knows the press counted.
                    tone(&speaker, 2600);
                    sound_until = elapsed + 40;
                    check_until = elapsed + CHECK_MS;
                }
                was_pressed = true;
                released_ms = 0;
            } else {
                was_pressed = false;
                released_ms += STEP_MS;
            }
        }
        speaker.disable();

        if defused {
            // Happy rising tune with the heart, then wait for a press
            // to play again.
            for hz in [523, 659, 784, 1047] {
                tone(&speaker, hz);
                display.show(&mut timer, HEART, 150);
            }
            speaker.disable();
            wait_release(&mut display, &mut timer, &mut a, &mut b, HEART);
            while pressed(&mut a, &mut b).is_none() {
                display.show(&mut timer, HEART, STEP_MS);
            }
        } else {
            // Boom: a harsh buzz that falls from 1000 Hz to 400 Hz.
            // It flips between two clashing pitches every 30 ms to sound
            // rough. The tiny speaker is very quiet below ~500 Hz, so
            // this stays in the range where the tick beeps are loud.
            // Each note is started exactly like a tick beep.
            // The buzz only plays for a wrong code; running out of time
            // shows the same explosion silently.
            let mut t = 0;
            let mut flip = false;
            while t < BOOM_MS {
                let base = 1000 - 600 * t / BOOM_MS;
                let hz = if flip { base * 5 / 4 } else { base };
                flip = !flip;

                speaker.disable();
                if wrong_code {
                    tone(&speaker, hz);
                }

                let frame = if t >= 500 {
                    SKULL
                } else if (t / 80) % 2 == 0 {
                    FULL
                } else {
                    BLANK
                };
                display.show(&mut timer, frame, 30);
                t += 30;
            }
            speaker.disable();
            display.show(&mut timer, SKULL, 1500);
        }
    }
}
