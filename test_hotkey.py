import ctypes
from ctypes import wintypes
import unittest
from unittest.mock import MagicMock, patch

from hotkey import F4Hotkey


class HotkeyTests(unittest.TestCase):
    def test_f4_no_repeat_flag_callback_and_cleanup(self):
        user32, kernel32, callback = MagicMock(), MagicMock(), MagicMock()
        kernel32.GetCurrentThreadId.return_value = 123
        messages = iter([1, 0])
        def receive(pointer, *_):
            result = next(messages)
            if result:
                message = ctypes.cast(pointer, ctypes.POINTER(wintypes.MSG)).contents
                message.message, message.wParam = 0x312, 1
            return result
        user32.GetMessageW.side_effect = receive
        with patch('hotkey.ctypes.WinDLL', side_effect=[user32, kernel32]):
            hotkey = F4Hotkey(callback)
            hotkey.run()
        user32.RegisterHotKey.assert_called_once_with(None, 1, 0x4000, 0x73)
        callback.assert_called_once_with()
        user32.UnregisterHotKey.assert_called_once_with(None, 1)
        self.assertIsNone(hotkey.error)
        self.assertTrue(hotkey.ready.is_set())

    def test_registration_conflict_is_reported(self):
        user32, kernel32 = MagicMock(), MagicMock()
        user32.RegisterHotKey.return_value = False
        with patch('hotkey.ctypes.WinDLL', side_effect=[user32, kernel32]), \
             patch('hotkey.ctypes.get_last_error', return_value=1409):
            hotkey = F4Hotkey(MagicMock())
            hotkey.run()
        self.assertIsInstance(hotkey.error, OSError)
        self.assertTrue(hotkey.ready.is_set())
        user32.UnregisterHotKey.assert_not_called()


if __name__ == '__main__':
    unittest.main()
