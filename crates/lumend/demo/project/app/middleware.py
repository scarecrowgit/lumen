"""Checks the token of every request."""
from app.api import Expired


def handle(api, token, action):
    try:
        session = api.authorize(token)
    except (Expired, KeyError):
        return 401, "log in again"
    return 200, action(session.user)
