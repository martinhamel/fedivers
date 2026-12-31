#!/usr/bin/env python3
"""Envoie les courriels en attente (liens de confirmation DeltaChat/courriel).

- Destinataire DeltaChat/chatmail : envoi chiffré via le bot DeltaChat
  (`deltachat-rpc-server`) et le contact SecureJoin existant.
- Autres destinataires : SMTP direct vers le MX du domaine (courriel simple).
"""
import email.utils
import json
import os
import select
import smtplib
import sqlite3
import ssl
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from email.message import EmailMessage

def _default_db_path():
    for volume in ("fedivers-data", "fedivers-m0-data"):
        candidate = f"/var/lib/docker/volumes/{volume}/_data/relay.db"
        if os.path.exists(candidate):
            return candidate
    return "/var/lib/docker/volumes/fedivers-data/_data/relay.db"


DB_PATH = os.environ.get("MAIL_DB", _default_db_path())
FROM_ADDR = os.environ.get("MAIL_FROM_ADDR", "veloinfo9@e2ee.wang")
FROM_NAME = os.environ.get("MAIL_FROM_NAME", "Vélo info")
DIRECT_FROM = os.environ.get("MAIL_DIRECT_FROM", "noreply@veloinfo.quebec")
BOT_DOMAINS = {
    d.strip().lower()
    for d in os.environ.get("MAIL_BOT_DOMAINS", "e2ee.wang").split(",")
    if d.strip()
}
RPC_BIN = os.environ.get("DC_RPC_BIN", "/home/fedora/fedivers/deltachat-rpc-server")
RPC_ACCOUNTS = os.environ.get("DC_ACCOUNTS_PATH", "/home/fedora/fedivers/dcbot")


def build_message(to_address, subject, body, from_addr):
    msg = EmailMessage()
    msg["From"] = email.utils.formataddr((FROM_NAME, from_addr))
    msg["To"] = to_address
    msg["Subject"] = subject
    msg["Date"] = email.utils.formatdate(localtime=False)
    msg["Message-ID"] = email.utils.make_msgid(domain=from_addr.split("@", 1)[-1])
    msg.set_content(body)
    return msg


def send_via_deltachat(to_address, subject, body):
    env = os.environ.copy()
    env["DC_ACCOUNTS_PATH"] = RPC_ACCOUNTS
    proc = subprocess.Popen(
        [RPC_BIN],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        env=env,
    )
    counter = 0

    def call(method, params=None, timeout=8):
        nonlocal counter
        counter += 1
        request_id = counter
        payload = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params or []}
        proc.stdin.write(json.dumps(payload) + "\n")
        proc.stdin.flush()
        deadline = time.time() + timeout
        while time.time() < deadline:
            ready, _, _ = select.select([proc.stdout], [], [], 0.2)
            if not ready:
                continue
            line = proc.stdout.readline()
            if not line:
                raise RuntimeError("deltachat-rpc-server terminé")
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if obj.get("id") == request_id:
                if "error" in obj:
                    raise RuntimeError(str(obj["error"]))
                return obj.get("result")
        raise RuntimeError(f"deltachat-rpc-server: délai dépassé pour {method}")

    try:
        accounts = call("get_all_account_ids") or []
        if not accounts:
            raise RuntimeError("aucun compte DeltaChat configuré")
        account_id = accounts[0]
        call("start_io", [account_id])
        contact_id = call("lookup_contact_id_by_addr", [account_id, to_address])
        if not contact_id:
            all_ids = call("get_contact_ids", [account_id, 0, None]) or []
            for candidate in all_ids:
                contact = call("get_contact", [account_id, candidate]) or {}
                address = str(contact.get("address", "")).lower()
                if address == to_address.lower():
                    contact_id = candidate
                    break
            if not contact_id and len(all_ids) == 1:
                # Le contact DeltaChat peut être joignable via une adresse
                # relais (ex. sweetfern.net) plutôt que son adresse principale.
                contact_id = all_ids[0]
        if not contact_id:
            raise RuntimeError(
                f"contact DeltaChat introuvable pour {to_address} (invite/QR requis)"
            )
        chat_id = call("get_chat_id_by_contact_id", [account_id, contact_id])
        if not chat_id:
            chat_id = call("create_chat_by_contact_id", [account_id, contact_id])
        message = {
            "text": f"{subject}\n\n{body}",
            "file": None,
            "filename": None,
            "viewtype": None,
            "quotedMessageId": None,
        }
        call("send_msg", [account_id, chat_id, message], timeout=15)
        # Laisse le temps au SMTP du bot d'envoyer le message chiffré.
        time.sleep(5)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            proc.kill()


def resolve_mx(domain):
    url = "https://dns.google/resolve?name=" + urllib.parse.quote(domain) + "&type=MX"
    with urllib.request.urlopen(url, timeout=10) as response:
        payload = json.load(response)
    exchanges = []
    for answer in payload.get("Answer", []):
        data = answer.get("data", "").strip().split()
        if len(data) >= 2:
            try:
                exchanges.append((int(data[0]), data[1].rstrip(".")))
            except ValueError:
                continue
    exchanges.sort()
    return [host for _, host in exchanges] or [domain]


def process_one(to_address, subject, body):
    domain = to_address.rsplit("@", 1)[-1].lower()
    if domain in BOT_DOMAINS:
        send_via_deltachat(to_address, subject, body)
        return
    msg = build_message(to_address, subject, body, DIRECT_FROM)
    last_error = None
    for host in resolve_mx(domain):
        try:
            with smtplib.SMTP(host, 25, timeout=12) as smtp:
                smtp.ehlo()
                smtp.sendmail(DIRECT_FROM, [to_address], msg.as_string())
                return
        except Exception as error:  # noqa: BLE001
            last_error = error
    raise RuntimeError(f"envoi direct impossible vers {domain}: {last_error}")


def loop():
    while True:
        try:
            conn = sqlite3.connect(DB_PATH, timeout=30)
            conn.execute("PRAGMA busy_timeout = 10000")
            rows = conn.execute(
                "SELECT id, to_address, subject, body FROM mail_outbox "
                "WHERE sent_at IS NULL AND error IS NULL ORDER BY id LIMIT 20"
            ).fetchall()
            for row_id, to_address, subject, body in rows:
                try:
                    process_one(to_address, subject, body)
                    conn.execute(
                        "UPDATE mail_outbox SET sent_at = datetime('now') WHERE id = ?",
                        (row_id,),
                    )
                except Exception as error:  # noqa: BLE001
                    print(f"mail {row_id} vers {to_address}: {error}", file=sys.stderr)
                    conn.execute(
                        "UPDATE mail_outbox SET error = ? WHERE id = ?",
                        (str(error)[:500], row_id),
                    )
                conn.commit()
            conn.close()
        except Exception as error:  # noqa: BLE001
            print(f"mailer: {error}", file=sys.stderr)
        time.sleep(2)


if __name__ == "__main__":
    loop()
