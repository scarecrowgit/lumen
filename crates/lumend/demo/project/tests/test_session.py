import unittest

from app.api import SESSION_TTL, Api, Expired


class Clock:
    now = 0.0

    def __call__(self):
        return self.now


class Sessions(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.api = Api(clock=self.clock)
        self.token = self.api.login("user")

    def test_new_session_works(self):
        self.assertEqual(self.api.authorize(self.token).user, "user")

    def test_unknown_token(self):
        with self.assertRaises(KeyError):
            self.api.authorize("nope")


if __name__ == "__main__":
    unittest.main()
