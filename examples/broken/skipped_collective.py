"""Rank 1 skips a collective, so rank 0 waits until the timeout."""

import time
from datetime import timedelta

import torch
import torch.distributed as dist

dist.init_process_group("gloo", timeout=timedelta(seconds=3))
if dist.get_rank() == 0:
    dist.all_reduce(torch.ones(1))
else:
    time.sleep(8)
