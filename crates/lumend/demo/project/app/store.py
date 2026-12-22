"""Sessions in memory."""
import secrets
from dataclasses import dataclass


@dataclass
class Session:
    user: str
    created_at: float
    last_seen: float


class Store:
    def __init__(self):
        self.sessions = {}

    def new(self, user, now):
        token = secrets.token_hex(8)
        self.sessions[token] = Session(user, now, now)
        return token

    def get(self, token):
        return self.sessions[token]

    def remove(self, token):
        self.sessions.pop(token, None)
