"""Who may call the API, and for how long."""
import time

from app.store import Store

SESSION_TTL = 60 * 60
TOUCH_EVERY = 60


class Expired(Exception):
    """The session is too old."""


class Api:
    def __init__(self, store=None, clock=time.monotonic):
        self.store = store or Store()
        self.clock = clock

    def login(self, user):
        return self.store.new(user, self.clock())

    def authorize(self, token):
        session = self.store.get(token)
        if self.clock() - session.created_at > SESSION_TTL:
            raise Expired(token)
        return session
