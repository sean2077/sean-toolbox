//! USB HID Usage (Page 0x07 Keyboard/Keypad & Page 0x0C Consumer) bidirectional
//! mapping tables for Linux evdev, Windows Set 1 scancodes, and macOS CGKeyCode,
//! plus per-peer physical modifier remapping.

use toolbox_core::{ModifierKey, ModifierMap};

pub const USAGE_PAGE_KEYBOARD: u8 = 0x07;
pub const USAGE_PAGE_CONSUMER: u8 = 0x0C;

// Standard USB HID Page 0x07 modifier & special usages.
pub const HID_KEY_ESCAPE: u16 = 0x29;
pub const HID_KEY_CAPS_LOCK: u16 = 0x39;
pub const HID_KEY_PRINT_SCREEN: u16 = 0x46;
pub const HID_KEY_SCROLL_LOCK: u16 = 0x47;
pub const HID_KEY_PAUSE: u16 = 0x48;
pub const HID_KEY_NUM_LOCK: u16 = 0x53;
pub const HID_KEY_LEFT_CTRL: u16 = 0xE0;
pub const HID_KEY_LEFT_SHIFT: u16 = 0xE1;
pub const HID_KEY_LEFT_ALT: u16 = 0xE2;
pub const HID_KEY_LEFT_SUPER: u16 = 0xE3;
pub const HID_KEY_RIGHT_CTRL: u16 = 0xE4;
pub const HID_KEY_RIGHT_SHIFT: u16 = 0xE5;
pub const HID_KEY_RIGHT_ALT: u16 = 0xE6;
pub const HID_KEY_RIGHT_SUPER: u16 = 0xE7;

// USB HID Page 0x0C Consumer media usages.
pub const HID_CONSUMER_NEXT_TRACK: u16 = 0x00B5;
pub const HID_CONSUMER_PREV_TRACK: u16 = 0x00B6;
pub const HID_CONSUMER_STOP: u16 = 0x00B7;
pub const HID_CONSUMER_PLAY_PAUSE: u16 = 0x00CD;
pub const HID_CONSUMER_MUTE: u16 = 0x00E2;
pub const HID_CONSUMER_VOL_UP: u16 = 0x00E9;
pub const HID_CONSUMER_VOL_DOWN: u16 = 0x00EA;

/// One physical key entry across HID, Linux evdev, Win32 Set 1 scancode, and macOS CGKeyCode.
#[derive(Debug, Clone, Copy)]
struct KeyEntry {
    hid: u16,
    evdev: u32,
    win_scan: u16,
    win_ext: bool,
    mac_code: Option<u16>,
}

/// Authoritative USB HID Page 0x07 keyboard table covering standard ANSI/ISO/PC/Mac keys.
const KEY_TABLE: &[KeyEntry] = &[
    // Letters A-Z (HID 0x04..=0x1D)
    KeyEntry {
        hid: 0x04,
        evdev: 30,
        win_scan: 0x1E,
        win_ext: false,
        mac_code: Some(0x00),
    }, // A
    KeyEntry {
        hid: 0x05,
        evdev: 48,
        win_scan: 0x30,
        win_ext: false,
        mac_code: Some(0x0B),
    }, // B
    KeyEntry {
        hid: 0x06,
        evdev: 46,
        win_scan: 0x2E,
        win_ext: false,
        mac_code: Some(0x08),
    }, // C
    KeyEntry {
        hid: 0x07,
        evdev: 32,
        win_scan: 0x20,
        win_ext: false,
        mac_code: Some(0x02),
    }, // D
    KeyEntry {
        hid: 0x08,
        evdev: 18,
        win_scan: 0x12,
        win_ext: false,
        mac_code: Some(0x0E),
    }, // E
    KeyEntry {
        hid: 0x09,
        evdev: 33,
        win_scan: 0x21,
        win_ext: false,
        mac_code: Some(0x03),
    }, // F
    KeyEntry {
        hid: 0x0A,
        evdev: 34,
        win_scan: 0x22,
        win_ext: false,
        mac_code: Some(0x05),
    }, // G
    KeyEntry {
        hid: 0x0B,
        evdev: 35,
        win_scan: 0x23,
        win_ext: false,
        mac_code: Some(0x04),
    }, // H
    KeyEntry {
        hid: 0x0C,
        evdev: 23,
        win_scan: 0x17,
        win_ext: false,
        mac_code: Some(0x22),
    }, // I
    KeyEntry {
        hid: 0x0D,
        evdev: 36,
        win_scan: 0x24,
        win_ext: false,
        mac_code: Some(0x26),
    }, // J
    KeyEntry {
        hid: 0x0E,
        evdev: 37,
        win_scan: 0x25,
        win_ext: false,
        mac_code: Some(0x28),
    }, // K
    KeyEntry {
        hid: 0x0F,
        evdev: 38,
        win_scan: 0x26,
        win_ext: false,
        mac_code: Some(0x25),
    }, // L
    KeyEntry {
        hid: 0x10,
        evdev: 50,
        win_scan: 0x32,
        win_ext: false,
        mac_code: Some(0x2E),
    }, // M
    KeyEntry {
        hid: 0x11,
        evdev: 49,
        win_scan: 0x31,
        win_ext: false,
        mac_code: Some(0x2D),
    }, // N
    KeyEntry {
        hid: 0x12,
        evdev: 24,
        win_scan: 0x18,
        win_ext: false,
        mac_code: Some(0x1F),
    }, // O
    KeyEntry {
        hid: 0x13,
        evdev: 25,
        win_scan: 0x19,
        win_ext: false,
        mac_code: Some(0x23),
    }, // P
    KeyEntry {
        hid: 0x14,
        evdev: 16,
        win_scan: 0x10,
        win_ext: false,
        mac_code: Some(0x0C),
    }, // Q
    KeyEntry {
        hid: 0x15,
        evdev: 19,
        win_scan: 0x13,
        win_ext: false,
        mac_code: Some(0x0F),
    }, // R
    KeyEntry {
        hid: 0x16,
        evdev: 31,
        win_scan: 0x1F,
        win_ext: false,
        mac_code: Some(0x01),
    }, // S
    KeyEntry {
        hid: 0x17,
        evdev: 20,
        win_scan: 0x14,
        win_ext: false,
        mac_code: Some(0x11),
    }, // T
    KeyEntry {
        hid: 0x18,
        evdev: 22,
        win_scan: 0x16,
        win_ext: false,
        mac_code: Some(0x20),
    }, // U
    KeyEntry {
        hid: 0x19,
        evdev: 47,
        win_scan: 0x2F,
        win_ext: false,
        mac_code: Some(0x09),
    }, // V
    KeyEntry {
        hid: 0x1A,
        evdev: 17,
        win_scan: 0x11,
        win_ext: false,
        mac_code: Some(0x0D),
    }, // W
    KeyEntry {
        hid: 0x1B,
        evdev: 45,
        win_scan: 0x2D,
        win_ext: false,
        mac_code: Some(0x07),
    }, // X
    KeyEntry {
        hid: 0x1C,
        evdev: 21,
        win_scan: 0x15,
        win_ext: false,
        mac_code: Some(0x10),
    }, // Y
    KeyEntry {
        hid: 0x1D,
        evdev: 44,
        win_scan: 0x2C,
        win_ext: false,
        mac_code: Some(0x06),
    }, // Z
    // Digits 1-0 (HID 0x1E..=0x27)
    KeyEntry {
        hid: 0x1E,
        evdev: 2,
        win_scan: 0x02,
        win_ext: false,
        mac_code: Some(0x12),
    }, // 1
    KeyEntry {
        hid: 0x1F,
        evdev: 3,
        win_scan: 0x03,
        win_ext: false,
        mac_code: Some(0x13),
    }, // 2
    KeyEntry {
        hid: 0x20,
        evdev: 4,
        win_scan: 0x04,
        win_ext: false,
        mac_code: Some(0x14),
    }, // 3
    KeyEntry {
        hid: 0x21,
        evdev: 5,
        win_scan: 0x05,
        win_ext: false,
        mac_code: Some(0x15),
    }, // 4
    KeyEntry {
        hid: 0x22,
        evdev: 6,
        win_scan: 0x06,
        win_ext: false,
        mac_code: Some(0x17),
    }, // 5
    KeyEntry {
        hid: 0x23,
        evdev: 7,
        win_scan: 0x07,
        win_ext: false,
        mac_code: Some(0x16),
    }, // 6
    KeyEntry {
        hid: 0x24,
        evdev: 8,
        win_scan: 0x08,
        win_ext: false,
        mac_code: Some(0x1A),
    }, // 7
    KeyEntry {
        hid: 0x25,
        evdev: 9,
        win_scan: 0x09,
        win_ext: false,
        mac_code: Some(0x1C),
    }, // 8
    KeyEntry {
        hid: 0x26,
        evdev: 10,
        win_scan: 0x0A,
        win_ext: false,
        mac_code: Some(0x19),
    }, // 9
    KeyEntry {
        hid: 0x27,
        evdev: 11,
        win_scan: 0x0B,
        win_ext: false,
        mac_code: Some(0x1D),
    }, // 0
    // Control & punctuation
    KeyEntry {
        hid: 0x28,
        evdev: 28,
        win_scan: 0x1C,
        win_ext: false,
        mac_code: Some(0x24),
    }, // Enter
    KeyEntry {
        hid: 0x29,
        evdev: 1,
        win_scan: 0x01,
        win_ext: false,
        mac_code: Some(0x35),
    }, // Escape
    KeyEntry {
        hid: 0x2A,
        evdev: 14,
        win_scan: 0x0E,
        win_ext: false,
        mac_code: Some(0x33),
    }, // Backspace
    KeyEntry {
        hid: 0x2B,
        evdev: 15,
        win_scan: 0x0F,
        win_ext: false,
        mac_code: Some(0x30),
    }, // Tab
    KeyEntry {
        hid: 0x2C,
        evdev: 57,
        win_scan: 0x39,
        win_ext: false,
        mac_code: Some(0x31),
    }, // Space
    KeyEntry {
        hid: 0x2D,
        evdev: 12,
        win_scan: 0x0C,
        win_ext: false,
        mac_code: Some(0x1B),
    }, // Minus
    KeyEntry {
        hid: 0x2E,
        evdev: 13,
        win_scan: 0x0D,
        win_ext: false,
        mac_code: Some(0x18),
    }, // Equal
    KeyEntry {
        hid: 0x2F,
        evdev: 26,
        win_scan: 0x1A,
        win_ext: false,
        mac_code: Some(0x21),
    }, // LeftBracket
    KeyEntry {
        hid: 0x30,
        evdev: 27,
        win_scan: 0x1B,
        win_ext: false,
        mac_code: Some(0x1E),
    }, // RightBracket
    KeyEntry {
        hid: 0x31,
        evdev: 43,
        win_scan: 0x2B,
        win_ext: false,
        mac_code: Some(0x2A),
    }, // Backslash
    KeyEntry {
        hid: 0x33,
        evdev: 39,
        win_scan: 0x27,
        win_ext: false,
        mac_code: Some(0x29),
    }, // Semicolon
    KeyEntry {
        hid: 0x34,
        evdev: 40,
        win_scan: 0x28,
        win_ext: false,
        mac_code: Some(0x27),
    }, // Quote
    KeyEntry {
        hid: 0x35,
        evdev: 41,
        win_scan: 0x29,
        win_ext: false,
        mac_code: Some(0x32),
    }, // Grave
    KeyEntry {
        hid: 0x36,
        evdev: 51,
        win_scan: 0x33,
        win_ext: false,
        mac_code: Some(0x2B),
    }, // Comma
    KeyEntry {
        hid: 0x37,
        evdev: 52,
        win_scan: 0x34,
        win_ext: false,
        mac_code: Some(0x2F),
    }, // Period
    KeyEntry {
        hid: 0x38,
        evdev: 53,
        win_scan: 0x35,
        win_ext: false,
        mac_code: Some(0x2C),
    }, // Slash
    KeyEntry {
        hid: 0x39,
        evdev: 58,
        win_scan: 0x3A,
        win_ext: false,
        mac_code: Some(0x39),
    }, // CapsLock
    // Function keys F1-F12
    KeyEntry {
        hid: 0x3A,
        evdev: 59,
        win_scan: 0x3B,
        win_ext: false,
        mac_code: Some(0x7A),
    }, // F1
    KeyEntry {
        hid: 0x3B,
        evdev: 60,
        win_scan: 0x3C,
        win_ext: false,
        mac_code: Some(0x78),
    }, // F2
    KeyEntry {
        hid: 0x3C,
        evdev: 61,
        win_scan: 0x3D,
        win_ext: false,
        mac_code: Some(0x63),
    }, // F3
    KeyEntry {
        hid: 0x3D,
        evdev: 62,
        win_scan: 0x3E,
        win_ext: false,
        mac_code: Some(0x76),
    }, // F4
    KeyEntry {
        hid: 0x3E,
        evdev: 63,
        win_scan: 0x3F,
        win_ext: false,
        mac_code: Some(0x60),
    }, // F5
    KeyEntry {
        hid: 0x3F,
        evdev: 64,
        win_scan: 0x40,
        win_ext: false,
        mac_code: Some(0x61),
    }, // F6
    KeyEntry {
        hid: 0x40,
        evdev: 65,
        win_scan: 0x41,
        win_ext: false,
        mac_code: Some(0x62),
    }, // F7
    KeyEntry {
        hid: 0x41,
        evdev: 66,
        win_scan: 0x42,
        win_ext: false,
        mac_code: Some(0x64),
    }, // F8
    KeyEntry {
        hid: 0x42,
        evdev: 67,
        win_scan: 0x43,
        win_ext: false,
        mac_code: Some(0x65),
    }, // F9
    KeyEntry {
        hid: 0x43,
        evdev: 68,
        win_scan: 0x44,
        win_ext: false,
        mac_code: Some(0x6D),
    }, // F10
    KeyEntry {
        hid: 0x44,
        evdev: 87,
        win_scan: 0x57,
        win_ext: false,
        mac_code: Some(0x67),
    }, // F11
    KeyEntry {
        hid: 0x45,
        evdev: 88,
        win_scan: 0x58,
        win_ext: false,
        mac_code: Some(0x6F),
    }, // F12
    // System & navigation
    KeyEntry {
        hid: 0x46,
        evdev: 99,
        win_scan: 0x37,
        win_ext: true,
        mac_code: Some(0x69),
    }, // PrintScreen / F13
    KeyEntry {
        hid: 0x47,
        evdev: 70,
        win_scan: 0x46,
        win_ext: false,
        mac_code: Some(0x6B),
    }, // ScrollLock / F14
    KeyEntry {
        hid: 0x48,
        evdev: 119,
        win_scan: 0x45,
        win_ext: false,
        mac_code: Some(0x71),
    }, // Pause / F15
    KeyEntry {
        hid: 0x49,
        evdev: 110,
        win_scan: 0x52,
        win_ext: true,
        mac_code: Some(0x72),
    }, // Insert / Help
    KeyEntry {
        hid: 0x4A,
        evdev: 102,
        win_scan: 0x47,
        win_ext: true,
        mac_code: Some(0x73),
    }, // Home
    KeyEntry {
        hid: 0x4B,
        evdev: 104,
        win_scan: 0x49,
        win_ext: true,
        mac_code: Some(0x74),
    }, // PageUp
    KeyEntry {
        hid: 0x4C,
        evdev: 111,
        win_scan: 0x53,
        win_ext: true,
        mac_code: Some(0x75),
    }, // Delete
    KeyEntry {
        hid: 0x4D,
        evdev: 107,
        win_scan: 0x4F,
        win_ext: true,
        mac_code: Some(0x77),
    }, // End
    KeyEntry {
        hid: 0x4E,
        evdev: 109,
        win_scan: 0x51,
        win_ext: true,
        mac_code: Some(0x79),
    }, // PageDown
    KeyEntry {
        hid: 0x4F,
        evdev: 106,
        win_scan: 0x4D,
        win_ext: true,
        mac_code: Some(0x7C),
    }, // Right
    KeyEntry {
        hid: 0x50,
        evdev: 105,
        win_scan: 0x4B,
        win_ext: true,
        mac_code: Some(0x7B),
    }, // Left
    KeyEntry {
        hid: 0x51,
        evdev: 108,
        win_scan: 0x50,
        win_ext: true,
        mac_code: Some(0x7D),
    }, // Down
    KeyEntry {
        hid: 0x52,
        evdev: 103,
        win_scan: 0x48,
        win_ext: true,
        mac_code: Some(0x7E),
    }, // Up
    // Numpad
    KeyEntry {
        hid: 0x53,
        evdev: 69,
        win_scan: 0x45,
        win_ext: true,
        mac_code: Some(0x47),
    }, // NumLock / Clear
    KeyEntry {
        hid: 0x54,
        evdev: 98,
        win_scan: 0x35,
        win_ext: true,
        mac_code: Some(0x4B),
    }, // KP /
    KeyEntry {
        hid: 0x55,
        evdev: 55,
        win_scan: 0x37,
        win_ext: false,
        mac_code: Some(0x43),
    }, // KP *
    KeyEntry {
        hid: 0x56,
        evdev: 74,
        win_scan: 0x4A,
        win_ext: false,
        mac_code: Some(0x4E),
    }, // KP -
    KeyEntry {
        hid: 0x57,
        evdev: 78,
        win_scan: 0x4E,
        win_ext: false,
        mac_code: Some(0x45),
    }, // KP +
    KeyEntry {
        hid: 0x58,
        evdev: 96,
        win_scan: 0x1C,
        win_ext: true,
        mac_code: Some(0x4C),
    }, // KP Enter
    KeyEntry {
        hid: 0x59,
        evdev: 79,
        win_scan: 0x4F,
        win_ext: false,
        mac_code: Some(0x53),
    }, // KP 1
    KeyEntry {
        hid: 0x5A,
        evdev: 80,
        win_scan: 0x50,
        win_ext: false,
        mac_code: Some(0x54),
    }, // KP 2
    KeyEntry {
        hid: 0x5B,
        evdev: 81,
        win_scan: 0x51,
        win_ext: false,
        mac_code: Some(0x55),
    }, // KP 3
    KeyEntry {
        hid: 0x5C,
        evdev: 75,
        win_scan: 0x4B,
        win_ext: false,
        mac_code: Some(0x56),
    }, // KP 4
    KeyEntry {
        hid: 0x5D,
        evdev: 76,
        win_scan: 0x4C,
        win_ext: false,
        mac_code: Some(0x57),
    }, // KP 5
    KeyEntry {
        hid: 0x5E,
        evdev: 77,
        win_scan: 0x4D,
        win_ext: false,
        mac_code: Some(0x58),
    }, // KP 6
    KeyEntry {
        hid: 0x5F,
        evdev: 71,
        win_scan: 0x47,
        win_ext: false,
        mac_code: Some(0x59),
    }, // KP 7
    KeyEntry {
        hid: 0x60,
        evdev: 72,
        win_scan: 0x48,
        win_ext: false,
        mac_code: Some(0x5B),
    }, // KP 8
    KeyEntry {
        hid: 0x61,
        evdev: 73,
        win_scan: 0x49,
        win_ext: false,
        mac_code: Some(0x5C),
    }, // KP 9
    KeyEntry {
        hid: 0x62,
        evdev: 82,
        win_scan: 0x52,
        win_ext: false,
        mac_code: Some(0x52),
    }, // KP 0
    KeyEntry {
        hid: 0x63,
        evdev: 83,
        win_scan: 0x53,
        win_ext: false,
        mac_code: Some(0x41),
    }, // KP .
    KeyEntry {
        hid: 0x64,
        evdev: 86,
        win_scan: 0x56,
        win_ext: false,
        mac_code: Some(0x0A),
    }, // ISO Non-US Backslash
    KeyEntry {
        hid: 0x65,
        evdev: 127,
        win_scan: 0x5D,
        win_ext: true,
        mac_code: Some(0x6E),
    }, // Application/Menu
    // Modifiers (HID 0xE0..=0xE7)
    KeyEntry {
        hid: HID_KEY_LEFT_CTRL,
        evdev: 29,
        win_scan: 0x1D,
        win_ext: false,
        mac_code: Some(0x3B),
    },
    KeyEntry {
        hid: HID_KEY_LEFT_SHIFT,
        evdev: 42,
        win_scan: 0x2A,
        win_ext: false,
        mac_code: Some(0x38),
    },
    KeyEntry {
        hid: HID_KEY_LEFT_ALT,
        evdev: 56,
        win_scan: 0x38,
        win_ext: false,
        mac_code: Some(0x3A),
    },
    KeyEntry {
        hid: HID_KEY_LEFT_SUPER,
        evdev: 125,
        win_scan: 0x5B,
        win_ext: true,
        mac_code: Some(0x37),
    },
    KeyEntry {
        hid: HID_KEY_RIGHT_CTRL,
        evdev: 97,
        win_scan: 0x1D,
        win_ext: true,
        mac_code: Some(0x3E),
    },
    KeyEntry {
        hid: HID_KEY_RIGHT_SHIFT,
        evdev: 54,
        win_scan: 0x36,
        win_ext: false,
        mac_code: Some(0x3C),
    },
    KeyEntry {
        hid: HID_KEY_RIGHT_ALT,
        evdev: 100,
        win_scan: 0x38,
        win_ext: true,
        mac_code: Some(0x3D),
    },
    KeyEntry {
        hid: HID_KEY_RIGHT_SUPER,
        evdev: 126,
        win_scan: 0x5C,
        win_ext: true,
        mac_code: Some(0x36),
    },
];

/// Consumer media keys (USB HID Page 0x0C) with Linux evdev + Win32 VK equivalents.
#[derive(Debug, Clone, Copy)]
struct ConsumerEntry {
    usage: u16,
    evdev: u32,
    win_vk: u16,
}

const CONSUMER_TABLE: &[ConsumerEntry] = &[
    ConsumerEntry {
        usage: HID_CONSUMER_MUTE,
        evdev: 113,
        win_vk: 0xAD,
    }, // VK_VOLUME_MUTE
    ConsumerEntry {
        usage: HID_CONSUMER_VOL_DOWN,
        evdev: 114,
        win_vk: 0xAE,
    }, // VK_VOLUME_DOWN
    ConsumerEntry {
        usage: HID_CONSUMER_VOL_UP,
        evdev: 115,
        win_vk: 0xAF,
    }, // VK_VOLUME_UP
    ConsumerEntry {
        usage: HID_CONSUMER_NEXT_TRACK,
        evdev: 163,
        win_vk: 0xB0,
    }, // VK_MEDIA_NEXT_TRACK
    ConsumerEntry {
        usage: HID_CONSUMER_PLAY_PAUSE,
        evdev: 164,
        win_vk: 0xB3,
    }, // VK_MEDIA_PLAY_PAUSE
    ConsumerEntry {
        usage: HID_CONSUMER_PREV_TRACK,
        evdev: 165,
        win_vk: 0xB1,
    }, // VK_MEDIA_PREV_TRACK
    ConsumerEntry {
        usage: HID_CONSUMER_STOP,
        evdev: 166,
        win_vk: 0xB2,
    }, // VK_MEDIA_STOP
];

pub fn evdev_to_hid(evdev: u32) -> Option<(u8, u16)> {
    if let Some(entry) = KEY_TABLE.iter().find(|e| e.evdev == evdev) {
        return Some((USAGE_PAGE_KEYBOARD, entry.hid));
    }
    if let Some(entry) = CONSUMER_TABLE.iter().find(|e| e.evdev == evdev) {
        return Some((USAGE_PAGE_CONSUMER, entry.usage));
    }
    None
}

pub fn hid_to_evdev(page: u8, usage: u16) -> Option<u32> {
    match page {
        USAGE_PAGE_KEYBOARD => KEY_TABLE.iter().find(|e| e.hid == usage).map(|e| e.evdev),
        USAGE_PAGE_CONSUMER => CONSUMER_TABLE
            .iter()
            .find(|e| e.usage == usage)
            .map(|e| e.evdev),
        _ => None,
    }
}

pub fn win32_scancode_to_hid(scancode: u16, extended: bool) -> Option<(u8, u16)> {
    KEY_TABLE
        .iter()
        .find(|e| e.win_scan == scancode && e.win_ext == extended)
        .map(|e| (USAGE_PAGE_KEYBOARD, e.hid))
}

pub fn win32_vk_to_consumer_hid(vk: u16) -> Option<(u8, u16)> {
    CONSUMER_TABLE
        .iter()
        .find(|e| e.win_vk == vk)
        .map(|e| (USAGE_PAGE_CONSUMER, e.usage))
}

pub fn hid_to_win32_scancode(page: u8, usage: u16) -> Option<(u16, bool)> {
    if page != USAGE_PAGE_KEYBOARD {
        return None;
    }
    KEY_TABLE
        .iter()
        .find(|e| e.hid == usage)
        .map(|e| (e.win_scan, e.win_ext))
}

pub fn hid_to_win32_consumer_vk(page: u8, usage: u16) -> Option<u16> {
    if page != USAGE_PAGE_CONSUMER {
        return None;
    }
    CONSUMER_TABLE
        .iter()
        .find(|e| e.usage == usage)
        .map(|e| e.win_vk)
}

/// Keys that require a Win32 Virtual-Key injection instead of `KEYEVENTF_SCANCODE`.
///
/// `Pause` (`0xE1 0x1D 0x45`) cannot be encoded via a single Set 1 scancode in
/// `KEYBDINPUT`, so injecting `VK_PAUSE` (`0x13`) directly is required.
pub const fn hid_to_win32_vk_override(page: u8, usage: u16) -> Option<u16> {
    if page == USAGE_PAGE_KEYBOARD && usage == HID_KEY_PAUSE {
        Some(0x13) // VK_PAUSE
    } else {
        None
    }
}

/// Returns `true` when holding this HID key should trigger typematic key
/// auto-repeat on OSes whose input injection APIs do not auto-repeat held keys
/// (Windows `SendInput` and macOS `CGEventPost`).
pub const fn is_repeatable_hid(page: u8, usage: u16) -> bool {
    match page {
        USAGE_PAGE_KEYBOARD => !matches!(
            usage,
            HID_KEY_CAPS_LOCK
                | HID_KEY_PRINT_SCREEN
                | HID_KEY_SCROLL_LOCK
                | HID_KEY_PAUSE
                | HID_KEY_NUM_LOCK
                | HID_KEY_LEFT_CTRL..=HID_KEY_RIGHT_SUPER
        ),
        USAGE_PAGE_CONSUMER => matches!(usage, HID_CONSUMER_VOL_UP | HID_CONSUMER_VOL_DOWN),
        _ => false,
    }
}

pub fn macos_keycode_to_hid(keycode: u16) -> Option<(u8, u16)> {
    KEY_TABLE
        .iter()
        .find(|e| e.mac_code == Some(keycode))
        .map(|e| (USAGE_PAGE_KEYBOARD, e.hid))
}

pub fn hid_to_macos_keycode(page: u8, usage: u16) -> Option<u16> {
    if page != USAGE_PAGE_KEYBOARD {
        return None;
    }
    KEY_TABLE
        .iter()
        .find(|e| e.hid == usage)
        .and_then(|e| e.mac_code)
}

/// Apply per-peer modifier remapping while preserving Left vs Right handness.
/// Returns `None` if the modifier is explicitly mapped to `ModifierKey::None`.
pub fn remap_hid_key(page: u8, usage: u16, map: ModifierMap) -> Option<(u8, u16)> {
    if page != USAGE_PAGE_KEYBOARD {
        return Some((page, usage));
    }
    let (target, right) = match usage {
        HID_KEY_LEFT_CTRL => (map.ctrl, false),
        HID_KEY_RIGHT_CTRL => (map.ctrl, true),
        HID_KEY_LEFT_SHIFT => (map.shift, false),
        HID_KEY_RIGHT_SHIFT => (map.shift, true),
        HID_KEY_LEFT_ALT => (map.alt, false),
        HID_KEY_RIGHT_ALT => (map.alt, true),
        HID_KEY_LEFT_SUPER => (map.super_key, false),
        HID_KEY_RIGHT_SUPER => (map.super_key, true),
        _ => return Some((page, usage)),
    };
    let remapped = match (target, right) {
        (ModifierKey::Ctrl, false) => HID_KEY_LEFT_CTRL,
        (ModifierKey::Ctrl, true) => HID_KEY_RIGHT_CTRL,
        (ModifierKey::Shift, false) => HID_KEY_LEFT_SHIFT,
        (ModifierKey::Shift, true) => HID_KEY_RIGHT_SHIFT,
        (ModifierKey::Alt, false) => HID_KEY_LEFT_ALT,
        (ModifierKey::Alt, true) => HID_KEY_RIGHT_ALT,
        (ModifierKey::Super, false) => HID_KEY_LEFT_SUPER,
        (ModifierKey::Super, true) => HID_KEY_RIGHT_SUPER,
        (ModifierKey::None, _) => return None,
    };
    Some((USAGE_PAGE_KEYBOARD, remapped))
}

/// Modifier bit flags used for local emergency-release / hotkey detection.
pub const MOD_CTRL: u8 = 0x01;
pub const MOD_SHIFT: u8 = 0x02;
pub const MOD_ALT: u8 = 0x04;
pub const MOD_SUPER: u8 = 0x08;

/// Individual bitmask for each of the 8 standard HID modifier keys (`0xE0..=0xE7`)
/// so releasing Right Shift does not clear a simultaneously held Left Shift.
pub const fn modifier_key_bit(page: u8, usage: u16) -> u8 {
    if page == USAGE_PAGE_KEYBOARD && usage >= HID_KEY_LEFT_CTRL && usage <= HID_KEY_RIGHT_SUPER {
        1u8 << (usage - HID_KEY_LEFT_CTRL)
    } else {
        0
    }
}

/// Collapse an 8-bit per-key modifier mask (from [`modifier_key_bit`]) into
/// `MOD_CTRL | MOD_SHIFT | MOD_ALT | MOD_SUPER`.
pub const fn collapsed_modifiers(key_bits: u8) -> u8 {
    let mut out = 0u8;
    if (key_bits & (0x01 | 0x10)) != 0 {
        out |= MOD_CTRL;
    }
    if (key_bits & (0x02 | 0x20)) != 0 {
        out |= MOD_SHIFT;
    }
    if (key_bits & (0x04 | 0x40)) != 0 {
        out |= MOD_ALT;
    }
    if (key_bits & (0x08 | 0x80)) != 0 {
        out |= MOD_SUPER;
    }
    out
}

pub const fn modifier_bit(page: u8, usage: u16) -> u8 {
    collapsed_modifiers(modifier_key_bit(page, usage))
}

/// Parse a simple shortcut string (such as `Ctrl+Alt+Shift+Escape`, `ScrollLock`,
/// or `Ctrl+Alt+1`) into `(modifier_mask, hid_usage)` for in-stream matching.
pub fn parse_hid_hotkey(spec: &str) -> Option<(u8, u16)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut mods = 0u8;
    let mut key: Option<u16> = None;
    for part in trimmed.split('+') {
        let token = part.trim().to_ascii_lowercase();
        match token.as_str() {
            "ctrl" | "control" => mods |= MOD_CTRL,
            "shift" => mods |= MOD_SHIFT,
            "alt" | "option" => mods |= MOD_ALT,
            "super" | "meta" | "win" | "cmd" | "command" => mods |= MOD_SUPER,
            other => {
                if key.is_some() {
                    return None;
                }
                key = key_name_to_hid(other);
                key?;
            }
        }
    }
    Some((mods, key?))
}

fn key_name_to_hid(name: &str) -> Option<u16> {
    if name.len() == 1 {
        let b = name.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(0x04 + (b - b'a') as u16);
        }
        if b.is_ascii_digit() {
            return Some(if b == b'0' {
                0x27
            } else {
                0x1E + (b - b'1') as u16
            });
        }
    }
    match name {
        "esc" | "escape" => Some(HID_KEY_ESCAPE),
        "enter" | "return" => Some(0x28),
        "tab" => Some(0x2B),
        "space" => Some(0x2C),
        "backspace" => Some(0x2A),
        "scrolllock" | "scroll_lock" => Some(HID_KEY_SCROLL_LOCK),
        "pause" => Some(0x48),
        "home" => Some(0x4A),
        "end" => Some(0x4D),
        "pageup" => Some(0x4B),
        "pagedown" => Some(0x4E),
        "left" => Some(0x50),
        "right" => Some(0x4F),
        "up" => Some(0x52),
        "down" => Some(0x51),
        "f1" => Some(0x3A),
        "f2" => Some(0x3B),
        "f3" => Some(0x3C),
        "f4" => Some(0x3D),
        "f5" => Some(0x3E),
        "f6" => Some(0x3F),
        "f7" => Some(0x40),
        "f8" => Some(0x41),
        "f9" => Some(0x42),
        "f10" => Some(0x43),
        "f11" => Some(0x44),
        "f12" => Some(0x45),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn key_table_has_unique_mappings_across_all_three_platforms() {
        let mut hids = HashSet::new();
        let mut evdevs = HashSet::new();
        let mut wins = HashSet::new();
        let mut macs = HashSet::new();
        for entry in KEY_TABLE {
            assert!(hids.insert(entry.hid), "duplicate hid 0x{:02x}", entry.hid);
            assert!(
                evdevs.insert(entry.evdev),
                "duplicate evdev {}",
                entry.evdev
            );
            assert!(
                wins.insert((entry.win_scan, entry.win_ext)),
                "duplicate win32 scan 0x{:02x} ext={}",
                entry.win_scan,
                entry.win_ext
            );
            if let Some(mac) = entry.mac_code {
                assert!(macs.insert(mac), "duplicate macos code 0x{mac:02x}");
            }
            assert_eq!(
                evdev_to_hid(entry.evdev),
                Some((USAGE_PAGE_KEYBOARD, entry.hid))
            );
            assert_eq!(
                hid_to_evdev(USAGE_PAGE_KEYBOARD, entry.hid),
                Some(entry.evdev)
            );
            assert_eq!(
                win32_scancode_to_hid(entry.win_scan, entry.win_ext),
                Some((USAGE_PAGE_KEYBOARD, entry.hid))
            );
            assert_eq!(
                hid_to_win32_scancode(USAGE_PAGE_KEYBOARD, entry.hid),
                Some((entry.win_scan, entry.win_ext))
            );
            if let Some(mac) = entry.mac_code {
                assert_eq!(
                    macos_keycode_to_hid(mac),
                    Some((USAGE_PAGE_KEYBOARD, entry.hid))
                );
                assert_eq!(
                    hid_to_macos_keycode(USAGE_PAGE_KEYBOARD, entry.hid),
                    Some(mac)
                );
            }
        }
    }

    #[test]
    fn macos_ctrl_super_remap_preserves_handness() {
        let map = ModifierMap::swap_ctrl_super();
        assert_eq!(
            remap_hid_key(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_CTRL, map),
            Some((USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_SUPER))
        );
        assert_eq!(
            remap_hid_key(USAGE_PAGE_KEYBOARD, HID_KEY_RIGHT_SUPER, map),
            Some((USAGE_PAGE_KEYBOARD, HID_KEY_RIGHT_CTRL))
        );
        assert_eq!(
            remap_hid_key(USAGE_PAGE_KEYBOARD, 0x06, map), // C unchanged
            Some((USAGE_PAGE_KEYBOARD, 0x06))
        );
    }

    #[test]
    fn hotkey_parser_handles_emergency_release_and_scroll_lock() {
        assert_eq!(
            parse_hid_hotkey("Ctrl+Alt+Shift+Escape"),
            Some((MOD_CTRL | MOD_ALT | MOD_SHIFT, HID_KEY_ESCAPE))
        );
        assert_eq!(
            parse_hid_hotkey("ScrollLock"),
            Some((0, HID_KEY_SCROLL_LOCK))
        );
        assert_eq!(parse_hid_hotkey(""), None);
    }

    #[test]
    fn repeatability_and_per_key_modifier_bits_behave_accurately() {
        assert!(is_repeatable_hid(USAGE_PAGE_KEYBOARD, 0x2A)); // Backspace
        assert!(is_repeatable_hid(USAGE_PAGE_KEYBOARD, 0x50)); // Left Arrow
        assert!(is_repeatable_hid(USAGE_PAGE_KEYBOARD, 0x04)); // A
        assert!(is_repeatable_hid(USAGE_PAGE_CONSUMER, HID_CONSUMER_VOL_UP));
        assert!(is_repeatable_hid(
            USAGE_PAGE_CONSUMER,
            HID_CONSUMER_VOL_DOWN
        ));
        assert!(!is_repeatable_hid(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_SHIFT));
        assert!(!is_repeatable_hid(USAGE_PAGE_KEYBOARD, HID_KEY_RIGHT_CTRL));
        assert!(!is_repeatable_hid(USAGE_PAGE_KEYBOARD, HID_KEY_CAPS_LOCK));
        assert!(!is_repeatable_hid(USAGE_PAGE_KEYBOARD, HID_KEY_NUM_LOCK));
        assert!(!is_repeatable_hid(USAGE_PAGE_KEYBOARD, HID_KEY_SCROLL_LOCK));
        assert!(!is_repeatable_hid(
            USAGE_PAGE_KEYBOARD,
            HID_KEY_PRINT_SCREEN
        ));
        assert!(!is_repeatable_hid(USAGE_PAGE_KEYBOARD, HID_KEY_PAUSE));
        assert!(!is_repeatable_hid(USAGE_PAGE_CONSUMER, HID_CONSUMER_MUTE));

        assert_eq!(
            hid_to_win32_vk_override(USAGE_PAGE_KEYBOARD, HID_KEY_PAUSE),
            Some(0x13)
        );
        assert_eq!(hid_to_win32_vk_override(USAGE_PAGE_KEYBOARD, 0x04), None);

        let lshift = modifier_key_bit(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_SHIFT);
        let rshift = modifier_key_bit(USAGE_PAGE_KEYBOARD, HID_KEY_RIGHT_SHIFT);
        assert_ne!(lshift, rshift);
        assert_eq!(collapsed_modifiers(lshift | rshift), MOD_SHIFT);
        assert_eq!(collapsed_modifiers((lshift | rshift) & !rshift), MOD_SHIFT);
        assert_eq!(collapsed_modifiers(0), 0);
    }
}
