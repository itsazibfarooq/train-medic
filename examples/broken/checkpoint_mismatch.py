import torch

saved = torch.nn.Linear(4, 1).state_dict()
model = torch.nn.Sequential(torch.nn.Linear(4, 1))
model.load_state_dict(saved)
