"""Exact official Debian guest image acquisition; used only inside Docker build."""
import hashlib
from pathlib import Path
import time
import urllib.request

GUEST_DIRECTORY = "https://cloud.debian.org/images/cloud/trixie/20261130-2678/"
GUEST_NAME = "debian-13-genericcloud-amd64-20261130-2678.qcow2"
GUEST_URL = GUEST_DIRECTORY + GUEST_NAME
GUEST_MIRROR_URL = "https://gemmei.ftp.acc.umu.se/images/cloud/trixie/20261130-2678/" + GUEST_NAME
GUEST_SHA512 = ("f5bb8e84eb2b99de53f38b2cfaad68364bdcebace3007235c367678f03b628d18b"
                "09fc20ee214c25c85a6f3e6eb4cdb68fce9978337e8939ca1f35d76ecf8407")


def copy_checked(source, destination, expected, limit, deadline=None):
    digest = hashlib.sha512()
    total = 0
    while True:
        if deadline is not None and time.monotonic() > deadline:
            raise ValueError(f"download deadline exceeded after {total} bytes")
        chunk = source.read(min(1024 * 1024, limit - total + 1))
        if not chunk:
            break
        total += len(chunk)
        if total > limit:
            raise ValueError("download size exceeded")
        digest.update(chunk)
        destination.write(chunk)
    if digest.hexdigest() != expected:
        raise ValueError("official guest checksum mismatch")
    return total


class OfficialHTTPS(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if newurl not in (GUEST_URL, GUEST_MIRROR_URL, GUEST_DIRECTORY + "SHA512SUMS"):
            raise ValueError("redirect outside exact reviewed official image URLs")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def download():
    opener = urllib.request.build_opener(OfficialHTTPS())
    with opener.open(GUEST_DIRECTORY + "SHA512SUMS", timeout=30) as response:
        sums = response.read(65537)
    if len(sums) > 65536:
        raise ValueError("oversized checksum document")
    if f"{GUEST_SHA512}  {GUEST_NAME}" not in sums.decode().splitlines():
        raise ValueError("official checksum document disagrees with pinned digest")
    Path("/opt/vm/SHA512SUMS").write_bytes(sums)
    deadline = time.monotonic() + 600
    with opener.open(GUEST_URL, timeout=30) as response, Path("/opt/vm/base.qcow2").open("xb") as output:
        count = copy_checked(response, output, GUEST_SHA512, 512 * 1024 * 1024, deadline)
    Path("/opt/vm/base.qcow2").chmod(0o444)
    print(f"Verified official Debian guest: {count} bytes, SHA512={GUEST_SHA512}", flush=True)


if __name__ == "__main__":
    download()
