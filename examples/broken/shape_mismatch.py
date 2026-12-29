import torch

encoder = torch.nn.Linear(16, 32)
head = torch.nn.Linear(64, 2)
print(head(encoder(torch.randn(8, 16))).shape)
