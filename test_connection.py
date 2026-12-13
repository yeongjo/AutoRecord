import unittest
from unittest.mock import patch

import autorecord


class ConnectionTests(unittest.TestCase):
    def test_refused_before_password_or_audio_capture(self):
        with patch("sys.argv", ["autorecord.py", "--port", "4456"]), \
             patch("autorecord.socket.create_connection", side_effect=ConnectionRefusedError) as connect, \
             patch("autorecord.getpass.getpass") as password:
            with self.assertRaisesRegex(RuntimeError, "127.0.0.1:4456"):
                autorecord.main()
            connect.assert_called_once_with(("127.0.0.1", 4456), timeout=3)
            password.assert_not_called()


if __name__ == "__main__":
    unittest.main()
