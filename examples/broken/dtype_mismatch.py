import torch

model = torch.nn.Linear(4, 1)
batch = torch.zeros(8, 4, dtype=torch.float64)
print(model(batch).shape)
