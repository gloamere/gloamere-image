"""Extract an already hash-verified source archive without unsafe tar paths."""
from pathlib import Path
import sys
import tarfile

archive = Path(sys.argv[1])
destination = Path(sys.argv[2])
destination.mkdir(parents=True, exist_ok=True)
with tarfile.open(archive) as source:
    source.extractall(destination, filter="data")
