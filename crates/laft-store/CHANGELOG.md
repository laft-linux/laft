
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(store)* [**breaking**] Record the option values of every package - ([12cd43b](https://github.com/laft-linux/laft/commit/12cd43bdef517d85017b92c2f3731ce0f0d452f0))
- *(store)* Tell the next generation number without reserving it - ([8b2aaf4](https://github.com/laft-linux/laft/commit/8b2aaf4600d2c82f127a704f33264dcf645019c1))
- *(store)* Journal live activations step by step - ([86a7fcb](https://github.com/laft-linux/laft/commit/86a7fcba943655bc237aa80a8adb6de009318f20))
- *(store)* Delete named generations - ([5972d63](https://github.com/laft-linux/laft/commit/5972d6388b837509a8993014b2a1f4f1ecaedc76))
- *(store)* Make an existing generation the default - ([a453a21](https://github.com/laft-linux/laft/commit/a453a2114aa4ed50c2b6487e38b08276211c6fe1))
- *(store)* Add and assemble outside a transaction - ([168d7bb](https://github.com/laft-linux/laft/commit/168d7bb7f41239d33b90aa82b52e7d1f3fcb5a99))
- *(store)* Stage generations, carry kernel modules and record boot - ([a79e7fa](https://github.com/laft-linux/laft/commit/a79e7fa044a83b9702a45746e0dc64c1256f349f))
- *(store)* Collect unreferenced generations, views and entries - ([f6e1d4d](https://github.com/laft-linux/laft/commit/f6e1d4dec51793420b8d463f94cc5cd5a6eb8999))
- *(store)* Add the store, views, generations and transactions - ([2bed64b](https://github.com/laft-linux/laft/commit/2bed64ba853f765880877833323b35bc7fa21ca2))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))
- Rank alternatives by the priority their recipe gives - ([ed4f1c3](https://github.com/laft-linux/laft/commit/ed4f1c3dd198eaf3f73863b650f376d49b9ea1b9))

### 🐛 Bug Fixes

- *(config)* Redact secrets from generation records - ([5f688ce](https://github.com/laft-linux/laft/commit/5f688cef9d24945d92a9e7b076042a12275c53ec))
- *(core)* Bound timestamps to the year 9999 - ([f66ad81](https://github.com/laft-linux/laft/commit/f66ad811e8d1ead4688322374e8cde9c9681416a))
- *(pkg)* Let write_package borrow its writer - ([33fa3cd](https://github.com/laft-linux/laft/commit/33fa3cd1be6932ef93f8541239dd78d06c02b98e))
- *(resolve)* Verify installed records against store manifests - ([53d2201](https://github.com/laft-linux/laft/commit/53d2201d6bf968b8f1eab803d89a818bcd0e0b47))
- *(store)* Protect pending records and preserve public plans - ([f335e89](https://github.com/laft-linux/laft/commit/f335e898ebb3ecebdb5f2e8ce5d2b1870118cf59))
- *(store)* Take the transaction lock on a read-only root - ([8ed2b5a](https://github.com/laft-linux/laft/commit/8ed2b5a92a16394b64bf8f0cc8740e3ece12340b))
- *(store)* Read entry manifests without following links - ([76e5b54](https://github.com/laft-linux/laft/commit/76e5b54438ab003530a07df540bd33806be4bc67))
- *(store)* Validate the entry an add finds in place - ([ad72e10](https://github.com/laft-linux/laft/commit/ad72e10515295c636a4fc3075181006792e11175))
- *(store)* Lock condemned views before garbage collection - ([7d1c5ea](https://github.com/laft-linux/laft/commit/7d1c5eae063fa059e26147f7e8032a2095fa96fe))
- *(store)* Retire symlinks without touching targets - ([43a7fe1](https://github.com/laft-linux/laft/commit/43a7fe1b57577bf5f9045dec014d6606a575345f))
- *(store)* Report the right file and avoid panics in records - ([274f6e8](https://github.com/laft-linux/laft/commit/274f6e8e5de283acbcea9052c16ebaf8ba873bf8))
- *(store)* Treat an empty boot id as unknown during recovery - ([2cd9fe1](https://github.com/laft-linux/laft/commit/2cd9fe1e46ba37668c62e775c909b6d69de0025e))
- *(store)* Fail garbage collection on unreadable records - ([8c6047f](https://github.com/laft-linux/laft/commit/8c6047f8d624b40d241b801e1b1831e53a012791))
- *(store)* Reject journals that name paths outside the store - ([dbeb57c](https://github.com/laft-linux/laft/commit/dbeb57c113bef2941b2501aa1563266d82f208f9))
- Harden the files the add step reads and writes - ([528b247](https://github.com/laft-linux/laft/commit/528b2471a0111706674d5af53c30fe4a9cf01f50))

### 🚜 Refactor

- *(core)* Share RFC 3339 timestamps - ([dee21fd](https://github.com/laft-linux/laft/commit/dee21fd101b8afa20fe9ba49765365d8426dc6e3))
- *(store)* Apply the alternatives the resolver chose - ([7905a55](https://github.com/laft-linux/laft/commit/7905a5553c03997e8b6489a5756745ea6822167c))
- *(store)* Type record times and drop unread journal fields - ([4d57801](https://github.com/laft-linux/laft/commit/4d57801ae2f2f6b000a95216c3852231e02d26fe))

### 📚 Documentation

- *(store)* Say the format 2 fields carry option values - ([2569774](https://github.com/laft-linux/laft/commit/2569774e62b42c649610adbb56f3b05fe580477e))

### 🧪 Testing

- *(store)* Pin the gc and session lock protocol - ([f37eca3](https://github.com/laft-linux/laft/commit/f37eca3595f6f12d6c7b360461ad5a6e5f796077))
- *(store)* Cover the refusals to delete needed generations - ([120a71f](https://github.com/laft-linux/laft/commit/120a71fe7c136374c3dfb472d5246e914ce0aeb8))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
