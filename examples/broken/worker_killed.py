import os
import signal

import torch


class Data(torch.utils.data.Dataset):
    def __len__(self):
        return 8

    def __getitem__(self, index):
        if index == 5:
            os.kill(os.getpid(), signal.SIGKILL)
        return torch.zeros(4)


if __name__ == "__main__":
    for batch in torch.utils.data.DataLoader(Data(), batch_size=2, num_workers=1):
        print(batch.shape)
