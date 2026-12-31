"""Protocol and persistence checks, run as pioneer only in disposable CI guests."""
import base64
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import socket
import subprocess
import sys
import tempfile
import time


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def psql(user, password, sql, reject=None):
    with tempfile.NamedTemporaryFile(mode="w") as pgpass:
        pgpass.write(f"127.0.0.1:5432:pioneer:{user}:{password}\n")
        pgpass.flush()
        result = subprocess.run(
            ["/usr/pgsql-19/bin/psql", "-XwAt", "-v", "ON_ERROR_STOP=1", "-h",
             "127.0.0.1", "-U", user, "-d", "pioneer"],
            input=sql, text=True, capture_output=True, timeout=15,
            env={"PGPASSFILE": pgpass.name, "LC_ALL": "C"},
        )
    if reject:
        require(result.returncode and reject in result.stderr, f"Unexpected rejection for {user}")
    else:
        require(result.returncode == 0, result.stderr)
    return result.stdout.strip()


def postgres(first):
    def admin(sql):
        return psql("pioneer", keys["postgres"], sql)

    psql("pioneer", "invalid", "SELECT 1", "password authentication failed")
    if first:
        admin(f"""
            CREATE TABLE public.os_probe (value text NOT NULL);
            INSERT INTO public.os_probe VALUES ('{marker}');
        """)
        admin("""
            BEGIN;
            CREATE EXTENSION pg_trgm;
            CREATE EXTENSION unaccent;
            CREATE EXTENSION ltree;
            CREATE EXTENSION hstore;
            CREATE EXTENSION citext;
            CREATE EXTENSION pgstattuple;
            ROLLBACK;
        """)
    require(admin("SELECT '[1,2]'::vector <-> '[1,3]'::vector") == "1", "vector unavailable")
    require(admin("SELECT rolcanlogin AND NOT (rolsuper OR rolcreatedb OR rolcreaterole) "
                  "AND pg_has_role(oid, 'pg_read_all_data', 'member') FROM pg_roles "
                  "WHERE rolname='pioneer_reader'") == "t", "Reader role mismatch")
    reader = ("pioneer_reader", keys["postgres-reader"])
    require(psql(*reader, "SELECT value FROM public.os_probe") == marker, "Postgres data changed")
    psql(*reader, "DELETE FROM public.os_probe", "permission denied")
    print("PostgreSQL roles, SCRAM, extensions and persistent data OK")


def reply(stream):
    line = stream.readline()
    require(line.endswith(b"\r\n"), "Missing KiviDB response")
    tag, value = line[:1], line[1:-2]
    if tag == b"*":
        return [reply(stream) for _ in range(int(value))]
    if tag == b"$":
        size = int(value)
        return None if size == -1 else stream.read(size + 2)[:-2]
    return line[:-2]


def kividb(first):
    with socket.create_connection(("127.0.0.1", 6379), timeout=5) as conn, conn.makefile("rb") as stream:
        def command(*args):
            data = f"*{len(args)}\r\n" + "".join(f"${len(arg)}\r\n{arg}\r\n" for arg in args)
            conn.sendall(data.encode("ascii"))
            return reply(stream)

        require(command("GET", "probe").startswith(b"-NOAUTH"), "KiviDB permits anonymous access")
        require(command("AUTH", "invalid").startswith(b"-"), "Bad KiviDB password accepted")
        require(command("AUTH", "default", keys["kividb"]) == b"+OK", "KiviDB auth failed")
        require(command("EVAL", "return 1", "0") == b":1", "Lua unavailable")
        require(command("ACL", "USERS") == [b"default"], "Unexpected KiviDB users")
        user = "pa_" + secrets.token_hex(16)
        require(command("ACL", "SETUSER", user, "reset", "on", "~app:*", "+get",
                        ">" + secrets.token_hex(32)) == b"+OK", "ACL creation failed")
        require(command("ACL", "DELUSER", user) == b":1", "ACL removal failed")
        if first:
            require(command("SET", "probe", marker) == b"+OK", "KiviDB write failed")
        require(command("GET", "probe") == marker.encode(), "KiviDB data changed")
    print("KiviDB authentication, Lua, ACL and persistent data OK")


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=")


def list_rooms(key):
    header = encode(b'{"alg":"HS256","typ":"JWT"}')
    payload = encode(json.dumps({
        "iss": "pioneer-os", "sub": "pioneer-gateway", "exp": int(time.time()) + 60,
        "video": {"roomList": True},
    }).encode())
    data = header + b"." + payload
    token = data + b"." + encode(hmac.digest(key.encode(), data, "sha256"))
    conn = http.client.HTTPConnection("127.0.0.1", 7880, timeout=5)
    try:
        conn.request("POST", "/twirp/livekit.RoomService/ListRooms", b"{}", {
            "Authorization": "Bearer " + token.decode(), "Content-Type": "application/json",
        })
        response = conn.getresponse()
        if response.status == 200:
            require(isinstance(json.loads(response.read()).get("rooms", []), list), "Bad ListRooms")
        return response.status
    finally:
        conn.close()


require(pwd.getpwuid(os.getuid()).pw_name == "pioneer", "Wrong service account")
keys = {}
for name in ("postgres", "postgres-reader", "kividb", "livekit"):
    value = (Path("/etc/pioneer/credentials") / name).read_text().strip()
    require(re.fullmatch("[0-9a-f]{64}", value) and value not in keys.values(), "Bad credential")
    keys[name] = value
marker = Path("/etc/machine-id").read_text().strip()
first_boot = sys.argv[1] == "first"
postgres(first_boot)
kividb(first_boot)
require(list_rooms("0" * 64) in (401, 403), "LiveKit did not reject an invalid signature")
require(list_rooms(keys["livekit"]) == 200, "LiveKit ListRooms failed")
print("LiveKit signed ListRooms and authentication rejection OK")
