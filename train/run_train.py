"""Entry point that works from any working directory (Surface wrapper jobs):
    python <repo>/train/run_train.py --config <repo>/train/configs/smoke.toml [--set key=value ...] [--fresh]
Exit 0 = finished, 75 = stopped by a STOP file (unsaved progress checkpointed first)."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from pipeline.loop import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main())
