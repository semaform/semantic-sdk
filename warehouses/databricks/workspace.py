"""Runs statements in a SQL warehouse, with the token of a profile."""

import configparser
import json
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

STATEMENTS = "/api/2.0/sql/statements"
SESSIONS = "/api/2.0/sql/sessions"
# The first statement can have to wait until the warehouse has started.
LONGEST = 600


class Trouble(Exception):
    """The run cannot go on. This says nothing about the SQL of a case."""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect would send the token to another place."""

    def redirect_request(self, *_):
        return None


@dataclass
class Answer:
    rows: list = field(default_factory=list)
    types: list = field(default_factory=list)
    # Of a statement that failed.
    state: str | None = None
    message: str = ""

    @property
    def failed(self):
        return self.state is not None


class Workspace:
    def __init__(self, profile, file=Path("~/.databrickscfg")):
        # Without a default section, a profile cannot take the token of another one.
        config = configparser.ConfigParser(interpolation=None, default_section="")
        try:
            config.read(file.expanduser())
        except (configparser.Error, UnicodeDecodeError):
            # The error would show the line, which can hold the token.
            raise Trouble(f"{file} cannot be read as profiles") from None
        if profile not in config:
            raise Trouble(f"{file} has no profile [{profile}]")
        values = {key: config[profile].get(key, "").strip() for key in ("host", "token", "warehouse_id")}
        missing = [key for key, value in values.items() if not value]
        if missing:
            raise Trouble(f"[{profile}] in {file} has no {', '.join(missing)}")
        self.host = values["host"].rstrip("/")
        if not self.host.startswith("https://"):
            raise Trouble(f"the host in [{profile}] has to start with https://")
        self.token, self.warehouse = values["token"], values["warehouse_id"]
        self.opener = urllib.request.build_opener(NoRedirect)

    def call(self, method, path, body=None):
        request = urllib.request.Request(
            self.host + path,
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"},
        )
        try:
            with self.opener.open(request, timeout=90) as answer:
                return json.load(answer)
        except urllib.error.HTTPError as error:
            text = error.read().decode(errors="replace").replace(self.token, "[token]")
            raise Trouble(f"{method} {path} gave {error.code}: {text[:500]}") from None
        except (OSError, ValueError) as error:
            raise Trouble(f"{method} {path}: {type(error).__name__}") from None


class Session:
    """A session with its own parameters. Close it, since a warehouse has room for few."""

    def __init__(self, workspace, parameters=()):
        self.workspace = workspace
        made = workspace.call("POST", SESSIONS, {"warehouse_id": workspace.warehouse})
        self.id = made["session_id"]
        try:
            for parameter, value in parameters:
                self.do(f"SET {parameter} = {value}")
        except Trouble:
            self.close()
            raise

    def run(self, sql):
        body = {
            "warehouse_id": self.workspace.warehouse,
            "session_id": self.id,
            "statement": sql,
            "wait_timeout": "50s",
        }
        answer = self.workspace.call("POST", STATEMENTS, body)
        end = time.monotonic() + LONGEST
        while answer["status"]["state"] in ("PENDING", "RUNNING"):
            path = f"{STATEMENTS}/{answer['statement_id']}"
            if time.monotonic() > end:
                self.workspace.call("POST", f"{path}/cancel")
                raise Trouble(f"a statement took more than {LONGEST} seconds: {sql[:200]}")
            time.sleep(1)
            answer = self.workspace.call("GET", path)
        return read(answer)

    def do(self, sql):
        """Runs a statement that has to succeed."""
        answer = self.run(sql)
        if answer.failed:
            raise Trouble(f"{answer.message}\n{sql[:500]}")
        return answer.rows

    def close(self):
        path = f"{SESSIONS}/{self.id}?warehouse_id={self.workspace.warehouse}"
        self.workspace.call("DELETE", path)


def read(answer):
    status = answer["status"]
    if status["state"] not in ("SUCCEEDED", "FAILED"):
        raise Trouble(f"a statement was stopped: {status['state']}")
    if status["state"] == "FAILED":
        message = status.get("error", {}).get("message", "no message")
        return Answer(state=status.get("sql_state", "none"), message=message)
    if answer["manifest"].get("truncated") or answer["manifest"].get("total_chunk_count", 1) > 1:
        raise Trouble("an answer has more rows than were expected")
    columns = answer["manifest"].get("schema", {}).get("columns", [])
    rows = answer.get("result", {}).get("data_array", [])
    return Answer(rows=rows, types=[it["type_text"] for it in columns])


def text(value):
    """A text literal."""
    return "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'"


def name(value):
    return "`" + value.replace("`", "``") + "`"
