"""Projord's recording storage, through the Training Program service's trainer-only routes
(cloud/tester). The trainer's secret comes from PANORAM_ADMIN_KEY (in the cloud, a Modal secret) or,
on a PC, %LOCALAPPDATA%\\Panoram\\trainer\\admin.key."""

import os
from pathlib import Path

import requests

SERVICE = os.environ.get("PANORAM_SERVICE", "https://panoram-tester.jmiller-08c.workers.dev")
ROOT = Path(os.environ.get("PANORAM_TRAINER_ROOT") or Path(os.environ.get("LOCALAPPDATA", ".")) / "Panoram" / "trainer")


class Store:
    def __init__(self):
        secret = os.environ.get("PANORAM_ADMIN_KEY") or (ROOT / "admin.key").read_text().strip()
        self.http = requests.Session()
        self.http.headers["Authorization"] = f"Bearer {secret}"

    def list(self, prefix: str) -> list:
        out, cursor = [], None
        while True:
            params = {"prefix": prefix}
            if cursor:
                params["cursor"] = cursor
            r = self.http.get(f"{SERVICE}/v1/admin/list", params=params, timeout=60)
            r.raise_for_status()
            body = r.json()
            out += body["objects"]
            cursor = body.get("cursor")
            if not cursor:
                return out

    def get(self, key: str) -> bytes | None:
        r = self.http.get(f"{SERVICE}/v1/admin/object", params={"key": key}, timeout=300)
        if r.status_code == 404:
            return None
        r.raise_for_status()
        return r.content

    def put(self, key: str, data: bytes):
        r = self.http.put(f"{SERVICE}/v1/admin/object", params={"key": key}, data=data, timeout=300)
        r.raise_for_status()

    def delete(self, key: str):
        r = self.http.delete(f"{SERVICE}/v1/admin/object", params={"key": key}, timeout=60)
        r.raise_for_status()

    def delete_recording(self, rec_key: str):
        """Deletes a recording ("<member>/<session>") and its inbox entry."""
        for f in ("video.h264", "detail.h264", "frames.jsonl", "meta.json"):
            self.delete(f"recordings/{rec_key}/{f}")
        self.delete(f"inbox/{rec_key}.json")
