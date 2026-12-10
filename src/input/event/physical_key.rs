macro_rules! physical_keys {
    ($consumer:ident) => {
        $consumer! {
            KeyA, true;
            KeyB, true;
            KeyC, true;
            KeyD, true;
            KeyE, true;
            KeyF, true;
            KeyG, true;
            KeyH, true;
            KeyI, true;
            KeyJ, true;
            KeyK, true;
            KeyL, true;
            KeyM, true;
            KeyN, true;
            KeyO, true;
            KeyP, true;
            KeyQ, true;
            KeyR, true;
            KeyS, true;
            KeyT, true;
            KeyU, true;
            KeyV, true;
            KeyW, true;
            KeyX, true;
            KeyY, true;
            KeyZ, true;
            Digit0, true;
            Digit1, true;
            Digit2, true;
            Digit3, true;
            Digit4, true;
            Digit5, true;
            Digit6, true;
            Digit7, true;
            Digit8, true;
            Digit9, true;
            Backquote, true;
            Backslash, true;
            BracketLeft, true;
            BracketRight, true;
            Comma, true;
            Equal, true;
            Minus, true;
            Period, true;
            Quote, true;
            Semicolon, true;
            Slash, true;
            Space, true;
            IntlBackslash, true;
            IntlRo, true;
            IntlYen, true;
            Convert, true;
            NonConvert, true;
            KanaMode, true;
            Lang1, true;
            Lang2, true;
            Lang3, true;
            Lang4, true;
            Lang5, true;
            Numpad0, true;
            Numpad1, true;
            Numpad2, true;
            Numpad3, true;
            Numpad4, true;
            Numpad5, true;
            Numpad6, true;
            Numpad7, true;
            Numpad8, true;
            Numpad9, true;
            NumpadAdd, true;
            NumpadSubtract, true;
            NumpadMultiply, true;
            NumpadDivide, true;
            NumpadDecimal, true;
            NumpadComma, true;
            NumpadEqual, true;
            NumpadEnter, false;
            NumLock, false;
            Enter, false;
            Escape, false;
            Tab, false;
            Backspace, false;
            Delete, false;
            Insert, false;
            Home, false;
            End, false;
            PageUp, false;
            PageDown, false;
            ArrowLeft, false;
            ArrowRight, false;
            ArrowUp, false;
            ArrowDown, false;
            CapsLock, false;
            ShiftLeft, false;
            ShiftRight, false;
            ControlLeft, false;
            ControlRight, false;
            AltLeft, false;
            AltRight, false;
            SuperLeft, false;
            SuperRight, false;
            ContextMenu, false;
            PrintScreen, false;
            ScrollLock, false;
            Pause, false;
            F1, false;
            F2, false;
            F3, false;
            F4, false;
            F5, false;
            F6, false;
            F7, false;
            F8, false;
            F9, false;
            F10, false;
            F11, false;
            F12, false;
            F13, false;
            F14, false;
            F15, false;
            F16, false;
            F17, false;
            F18, false;
            F19, false;
            F20, false;
            F21, false;
            F22, false;
            F23, false;
            F24, false;
        }
    };
}

macro_rules! declare {
    ($($key:ident, $text:literal;)*) => {
        /// Keyboard positions, independent of the active text layout. Letter names describe US key positions, not committed characters.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum PhysicalKey { $($key,)* }

        impl PhysicalKey {
            pub(crate) fn is_text_entry(self) -> bool {
                match self { $(Self::$key => $text,)* }
            }
        }
    };
}

physical_keys!(declare);
