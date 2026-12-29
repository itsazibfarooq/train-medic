"""Rank 1 hits a shape error; rank 0 only sees its peer disappear."""

from datetime import timedelta

import torch
import torch.distributed as dist

dist.init_process_group("gloo", timeout=timedelta(seconds=20))
rank = dist.get_rank()
total = torch.ones(1)
dist.all_reduce(total)
if rank == 1:
    torch.nn.Linear(4, 1)(torch.randn(8, 5))
dist.all_reduce(total)
