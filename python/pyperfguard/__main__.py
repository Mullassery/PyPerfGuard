"""``python -m pyperfguard ARGS`` runs the native binary with ARGS."""

import subprocess
import sys

from . import BinaryNotFoundError, binary


def main() -> int:
    try:
        exe = binary()
    except BinaryNotFoundError as exc:
        print(f"pyperfguard: {exc}", file=sys.stderr)
        return 2
    return subprocess.call([str(exe), *sys.argv[1:]])


if __name__ == "__main__":
    sys.exit(main())
