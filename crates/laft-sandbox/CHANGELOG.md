
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(build)* Share the job budget through a jobserver - ([a149e83](https://github.com/laft-linux/laft/commit/a149e83646100d76caaef281cf0b0376d7f5bf88))
- *(build)* Run independent builds in parallel - ([ce686c0](https://github.com/laft-linux/laft/commit/ce686c05d8dfbf6757f86331c9416eaf6076c1c1))
- *(laft-sandbox)* Run a command as another user - ([88ec244](https://github.com/laft-linux/laft/commit/88ec244c4ed70b6ec4ff44b537851a18a17232e6))
- *(sandbox)* Map a check user for check phases - ([e53c33e](https://github.com/laft-linux/laft/commit/e53c33e5734c593fd7f20b3fd61ff302d15c771a))
- *(sandbox)* Give a build shared memory of its own in /dev/shm - ([caa0fd4](https://github.com/laft-linux/laft/commit/caa0fd4ff6e38c5dfada10d0be4401c531bee294))
- *(sandbox)* Name the loopback interface of a build localhost - ([650d6b6](https://github.com/laft-linux/laft/commit/650d6b61a26c3c97c177c4373911daf540195dac))
- *(sandbox)* Bring up the loopback interface of a build - ([2235ac0](https://github.com/laft-linux/laft/commit/2235ac0ffbb39a202a73cd5a1e2e1337c4e5be72))
- *(sandbox)* Name the user and group of a build in /etc - ([c6830b6](https://github.com/laft-linux/laft/commit/c6830b65a9c29a749f425d2b6d35d88fc330e713))
- *(sandbox)* Give builds pseudo-terminals of their own - ([743d24f](https://github.com/laft-linux/laft/commit/743d24fa506b4fd63ea3e51e916dd475a17e9083))
- *(sandbox)* Run commands inside an existing root tree - ([1206e46](https://github.com/laft-linux/laft/commit/1206e461b7fb2bb0c5b2cb25dd92d932ded9f91e))
- *(sandbox)* Enter a private mount namespace for the store worker - ([9482539](https://github.com/laft-linux/laft/commit/9482539e20ecaa229af9a9ee3d517f38ac9355af))
- *(sandbox)* Reset inherited process state and read saved ids - ([f80a62e](https://github.com/laft-linux/laft/commit/f80a62e1de8c66d919764fbec0fa5ddbbdec1ffb))
- *(sandbox)* Run fixed programs over a tree as nobody - ([395369b](https://github.com/laft-linux/laft/commit/395369bdd8466ccf9f2c0fd2067892986960f81e))
- *(sandbox)* Bind host name resolution files with host network - ([0d7b0af](https://github.com/laft-linux/laft/commit/0d7b0af69da4e1435aebfd9ce8ff9d487b784524))
- *(sandbox)* Mount a view over the generation's usr for laft-enter - ([3fade40](https://github.com/laft-linux/laft/commit/3fade40d47bddd9f5fb9b9c2a9192b831b947529))
- *(sandbox)* Run build commands in an unprivileged sandbox - ([5c3e3ec](https://github.com/laft-linux/laft/commit/5c3e3ec8346a57cf1fbf8ebaa7808c305bc20336))
- Bind the host CA trust into fetch sandboxes - ([ed2e929](https://github.com/laft-linux/laft/commit/ed2e929d4891375b701fb9f4683b3e5c92ebd59f))

### 🐛 Bug Fixes

- *(build)* Refuse an unmappable check user in every phases path - ([ac8b92e](https://github.com/laft-linux/laft/commit/ac8b92e2117bfb143a5ea5572640f01c5d796941))
- *(builds)* Name namespace refusals only at their steps - ([19de73c](https://github.com/laft-linux/laft/commit/19de73cb35ea4e291b57194b5fe13fc3b9b05e3b))
- *(builds)* Publish only what laft-build reports, with buildinfo - ([378291a](https://github.com/laft-linux/laft/commit/378291a7507cf8b19859aa25d4db06dc7f79a41e))
- *(enter)* Correct misleading docs and the input limit message - ([9fdbc7d](https://github.com/laft-linux/laft/commit/9fdbc7d2bba1a60ccec0c07f3e5b208b284eb6e3))
- *(laft-sandbox)* Check ids and set no new privs - ([1d61d03](https://github.com/laft-linux/laft/commit/1d61d03932ee712f918fcf1494b7a2054b97a86d))
- *(sandbox)* Mount only supported CA bundles for fetches - ([119be9c](https://github.com/laft-linux/laft/commit/119be9cd1bbf83c0b272a1d55817318524c94d1a))
- *(sandbox)* Tie mapped children to their mapper - ([a0d91e6](https://github.com/laft-linux/laft/commit/a0d91e614c6f471dc62a49fbabfc49c2032a6f69))
- *(sandbox)* Map ids from a root caller before it unshares - ([d668a92](https://github.com/laft-linux/laft/commit/d668a92ee8bcb46624f3144dc9782a07b176c34d))
- *(sandbox)* Map ids in sandboxes nested inside a build sandbox - ([583c7ba](https://github.com/laft-linux/laft/commit/583c7ba567772bfd078657d37264ff8780f1adea))
- *(sandbox)* Run check phases as root in a nested build sandbox - ([f421c5b](https://github.com/laft-linux/laft/commit/f421c5bf3cf119ca8cc33cb743c3974cbabd821e))
- *(sandbox)* Give the check user an effect only in a build sandbox - ([dc5c73e](https://github.com/laft-linux/laft/commit/dc5c73ebb5158936bc85578c94221f9d20a265f8))
- *(sandbox)* Document the check user id without a private link - ([acda2e3](https://github.com/laft-linux/laft/commit/acda2e38181347bb7d6504966a81e5eebe1fbee7))
- *(sandbox)* Give a command run for its output a session - ([7df1780](https://github.com/laft-linux/laft/commit/7df17802ddec8590e2e9f276199dac9740e0f14d))
- *(sandbox)* Kill a sandbox when the thread that spawned it ends - ([fca48b0](https://github.com/laft-linux/laft/commit/fca48b05f78134740e3f211f2dbe9ab4b2bd020e))
- *(sandbox)* Run a batch command in a session without a terminal - ([50cdc95](https://github.com/laft-linux/laft/commit/50cdc95e67cad8af38bdb1413db4b060044fb186))
- *(sandbox)* Give every signal its default disposition in a build - ([5a094fb](https://github.com/laft-linux/laft/commit/5a094fb908e8062eb714576d7ea2363310c5f2cc))
- *(sandbox)* Pass the loopback request as musl's ioctl type - ([02853d6](https://github.com/laft-linux/laft/commit/02853d657998b29e1e6dcfe6fcffa974bf066b50))
- *(sandbox)* Enter the private namespace one way for views too - ([d9463e5](https://github.com/laft-linux/laft/commit/d9463e5dd01856c9c8b8a1bd989a790d115cb328))
- *(sandbox)* Report errors honestly and skip view-side links - ([acb9dd9](https://github.com/laft-linux/laft/commit/acb9dd90ea2e3b72601dac4373004e27cec8cbbd))

### 🎨 Styling

- *(sandbox)* Join the root id map arm onto one line - ([4f597e6](https://github.com/laft-linux/laft/commit/4f597e6dd2c511fa2d231fb29d44af18c79a801a))

### 🧪 Testing

- *(sandbox)* Cover the stop flag of a caught signal - ([37a3c10](https://github.com/laft-linux/laft/commit/37a3c10b4db1c1b62e6afcf91e44d8f0d092abb0))
- *(sandbox)* Show a linked mount point is refused - ([93a1899](https://github.com/laft-linux/laft/commit/93a18997f46f15a81cacbc99e18e794eecf6aa06))
- Write stand-in programs from a child process - ([f503eaf](https://github.com/laft-linux/laft/commit/f503eafe2ac748e9a51597c0f144d960caec8f48))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
