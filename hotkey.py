"""Windows F4 global hotkey, with OS auto-repeat disabled."""
import ctypes
from ctypes import wintypes
import threading


class F4Hotkey:
    def __init__(self, callback):
        self.callback = callback
        self.ready = threading.Event()
        self.error = None
        self.thread_id = None

    def start(self):
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()
        if not self.ready.wait(5):
            raise OSError("F4 단축키 초기화 시간이 초과되었습니다.")
        if self.error:
            raise self.error

    def run(self):
        registered = False
        try:
            self.user32 = ctypes.WinDLL("user32", use_last_error=True)
            kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
            kernel32.GetCurrentThreadId.restype = wintypes.DWORD
            self.user32.RegisterHotKey.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.UINT, wintypes.UINT]
            self.user32.UnregisterHotKey.argtypes = [wintypes.HWND, ctypes.c_int]
            self.user32.GetMessageW.argtypes = [ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT]
            self.user32.GetMessageW.restype = ctypes.c_int
            self.user32.PeekMessageW.argtypes = [ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT, wintypes.UINT]
            self.user32.PostThreadMessageW.argtypes = [wintypes.DWORD, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
            self.thread_id = kernel32.GetCurrentThreadId()
            message = wintypes.MSG()
            self.user32.PeekMessageW(ctypes.byref(message), None, 0, 0, 0)
            if not self.user32.RegisterHotKey(None, 1, 0x4000, 0x73):  # MOD_NOREPEAT, VK_F4
                raise ctypes.WinError(ctypes.get_last_error())
            registered = True
            self.ready.set()
            while True:
                result = self.user32.GetMessageW(ctypes.byref(message), None, 0, 0)
                if result == -1:
                    raise ctypes.WinError(ctypes.get_last_error())
                if result == 0:
                    break
                if message.message == 0x312 and message.wParam == 1:  # WM_HOTKEY
                    self.callback()
        except Exception as exc:
            self.error = exc
        finally:
            self.ready.set()
            if registered:
                self.user32.UnregisterHotKey(None, 1)

    def close(self):
        if self.thread_id is not None and self.thread.is_alive():
            self.user32.PostThreadMessageW(self.thread_id, 0x12, 0, 0)  # WM_QUIT
            self.thread.join(timeout=2)
