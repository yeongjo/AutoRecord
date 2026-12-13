"""Store only AutoRecord's OBS password in Windows Credential Manager."""
import ctypes
from ctypes import wintypes
import os


class Credential(ctypes.Structure):
    _fields_ = [
        ("Flags", wintypes.DWORD), ("Type", wintypes.DWORD),
        ("TargetName", wintypes.LPWSTR), ("Comment", wintypes.LPWSTR),
        ("LastWritten", wintypes.FILETIME), ("CredentialBlobSize", wintypes.DWORD),
        ("CredentialBlob", ctypes.POINTER(ctypes.c_ubyte)), ("Persist", wintypes.DWORD),
        ("AttributeCount", wintypes.DWORD), ("Attributes", ctypes.c_void_p),
        ("TargetAlias", wintypes.LPWSTR), ("UserName", wintypes.LPWSTR),
    ]


def _api():
    if os.name != "nt":
        raise OSError("Windows Credential Manager is unavailable")
    api = ctypes.WinDLL("Advapi32.dll", use_last_error=True)
    api.CredReadW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                             ctypes.POINTER(ctypes.POINTER(Credential))]
    api.CredReadW.restype = wintypes.BOOL
    api.CredWriteW.argtypes = [ctypes.POINTER(Credential), wintypes.DWORD]
    api.CredWriteW.restype = wintypes.BOOL
    api.CredFree.argtypes = [ctypes.c_void_p]
    api.CredFree.restype = None
    return api


def read_password(target):
    api = _api()
    credential = ctypes.POINTER(Credential)()
    if not api.CredReadW(target, 1, 0, ctypes.byref(credential)):
        error = ctypes.get_last_error()
        if error == 1168:  # ERROR_NOT_FOUND
            return None
        raise ctypes.WinError(error)
    try:
        item = credential.contents
        return ctypes.string_at(item.CredentialBlob, item.CredentialBlobSize).decode("utf-16-le")
    finally:
        api.CredFree(credential)


def write_password(target, password):
    api = _api()
    encoded = password.encode("utf-16-le")
    if len(encoded) > 2560:
        raise OSError("Password exceeds Windows credential size limit")
    blob = ctypes.create_string_buffer(encoded)
    credential = Credential(Type=1, TargetName=target, UserName="OBS",
                            CredentialBlobSize=len(encoded),
                            CredentialBlob=ctypes.cast(blob, ctypes.POINTER(ctypes.c_ubyte)),
                            Persist=2)  # CRED_PERSIST_LOCAL_MACHINE: this user on this PC only.
    try:
        if not api.CredWriteW(ctypes.byref(credential), 0):
            raise ctypes.WinError(ctypes.get_last_error())
    finally:
        ctypes.memset(blob, 0, len(blob))
