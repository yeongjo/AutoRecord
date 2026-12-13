import ctypes
from ctypes import wintypes
import os
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch
import uuid

from obsws_python.error import OBSSDKError, OBSSDKTimeoutError

import autorecord
import credentials


class CredentialTests(unittest.TestCase):
    @unittest.skipUnless(os.name == 'nt', 'Windows Credential Manager required')
    def test_native_roundtrip_uses_only_a_unique_test_credential(self):
        target = 'AutoRecord/Test/' + uuid.uuid4().hex
        api = credentials._api()
        api.CredDeleteW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD]
        api.CredDeleteW.restype = wintypes.BOOL
        try:
            self.assertIsNone(credentials.read_password(target))
            credentials.write_password(target, 'test-한글-🔑')
            self.assertEqual(credentials.read_password(target), 'test-한글-🔑')
            credentials.write_password(target, 'replacement')
            self.assertEqual(credentials.read_password(target), 'replacement')
        finally:
            if not api.CredDeleteW(target, 1, 0) and ctypes.get_last_error() != 1168:
                raise ctypes.WinError(ctypes.get_last_error())

    def test_read_distinguishes_missing_credential_from_storage_error(self):
        with patch('credentials._api') as api, patch('credentials.ctypes.get_last_error', return_value=1168):
            api.return_value.CredReadW.return_value = False
            self.assertIsNone(credentials.read_password('AutoRecord/Test/missing'))
        with patch('credentials._api') as api, patch('credentials.ctypes.get_last_error', return_value=5):
            api.return_value.CredReadW.return_value = False
            with self.assertRaises(OSError):
                credentials.read_password('AutoRecord/Test/denied')

    def test_write_error_does_not_include_password(self):
        secret = 'never-print-this-secret'
        with patch('credentials._api') as api, patch('credentials.ctypes.get_last_error', return_value=5):
            api.return_value.CredWriteW.return_value = False
            with self.assertRaises(OSError) as failed:
                credentials.write_password('AutoRecord/Test/denied', secret)
        self.assertNotIn(secret, str(failed.exception))


class AutomaticAuthenticationTests(unittest.TestCase):
    def setUp(self):
        self.obs = SimpleNamespace(ReqClient=MagicMock())
        self.client = self.obs.ReqClient.return_value
        self.environment = patch.dict(os.environ, {}, clear=True)
        self.environment.start()
        self.addCleanup(self.environment.stop)

    def test_first_success_is_saved_only_after_status_check(self):
        with patch('autorecord.read_password', return_value=None), \
             patch('autorecord.getpass.getpass', return_value='new-password') as prompt, \
             patch('autorecord.write_password') as save, patch('builtins.print'):
            self.client.get_record_status.side_effect = lambda: save.assert_not_called()
            client, password = autorecord.connect_obs(self.obs, 4456)
        self.assertIs(client, self.client)
        self.assertEqual(password, 'new-password')
        prompt.assert_called_once()
        save.assert_called_once_with('AutoRecord/OBS/127.0.0.1:4456', 'new-password')

    def test_saved_password_does_not_prompt_or_rewrite(self):
        with patch('autorecord.read_password', return_value='saved') as read, \
             patch('autorecord.getpass.getpass') as prompt, patch('autorecord.write_password') as save:
            autorecord.connect_obs(self.obs, 4455)
        read.assert_called_once_with('AutoRecord/OBS/127.0.0.1:4455')
        prompt.assert_not_called()
        save.assert_not_called()
        self.assertEqual(self.obs.ReqClient.call_args.kwargs['password'], 'saved')

    def test_rejected_saved_and_typed_passwords_are_not_saved(self):
        self.obs.ReqClient.side_effect = [OBSSDKError('failed to identify client with the server'),
                                        OBSSDKError('failed to identify client with the server'), self.client]
        with patch('autorecord.read_password', return_value='old'), \
             patch('autorecord.getpass.getpass', side_effect=['wrong', 'correct']) as prompt, \
             patch('autorecord.write_password') as save, patch('builtins.print'):
            autorecord.connect_obs(self.obs, 4455)
        self.assertEqual(prompt.call_count, 2)
        save.assert_called_once_with('AutoRecord/OBS/127.0.0.1:4455', 'correct')

    def test_environment_override_does_not_access_credential_storage(self):
        with patch.dict(os.environ, {'OBS_WEBSOCKET_PASSWORD': 'explicit'}), \
             patch('autorecord.read_password') as read, patch('autorecord.write_password') as save, \
             patch('autorecord.getpass.getpass') as prompt:
            autorecord.connect_obs(self.obs, 4455)
        read.assert_not_called()
        save.assert_not_called()
        prompt.assert_not_called()

    def test_failed_environment_override_is_not_silently_replaced(self):
        self.obs.ReqClient.side_effect = OBSSDKError('failed to identify client with the server')
        with patch.dict(os.environ, {'OBS_WEBSOCKET_PASSWORD': 'wrong-explicit'}), \
             patch('autorecord.getpass.getpass') as prompt:
            with self.assertRaises(OBSSDKError):
                autorecord.connect_obs(self.obs, 4455)
        prompt.assert_not_called()

    def test_connection_timeout_does_not_prompt_or_save(self):
        self.obs.ReqClient.side_effect = OBSSDKTimeoutError('connection timed out')
        with patch('autorecord.read_password', return_value='saved'), \
             patch('autorecord.getpass.getpass') as prompt, patch('autorecord.write_password') as save:
            with self.assertRaises(OBSSDKTimeoutError):
                autorecord.connect_obs(self.obs, 4455)
        prompt.assert_not_called()
        save.assert_not_called()

    def test_storage_failures_do_not_block_a_successful_connection(self):
        with patch('autorecord.read_password', side_effect=OSError('read denied')), \
             patch('autorecord.getpass.getpass', return_value='typed'), \
             patch('autorecord.write_password', side_effect=OSError('write denied')), patch('builtins.print') as output:
            client, password = autorecord.connect_obs(self.obs, 4455)
        self.assertIs(client, self.client)
        self.assertEqual(password, 'typed')
        self.assertEqual(output.call_count, 2)
        self.assertNotIn('typed', str(output.call_args_list))

    def test_failed_status_does_not_save_and_closes_client(self):
        self.client.get_record_status.side_effect = OSError('disconnected')
        with patch('autorecord.read_password', return_value=None), \
             patch('autorecord.getpass.getpass', return_value='typed'), patch('autorecord.write_password') as save:
            with self.assertRaises(OSError):
                autorecord.connect_obs(self.obs, 4455)
        save.assert_not_called()
        self.client.disconnect.assert_called_once()


if __name__ == '__main__':
    unittest.main()
