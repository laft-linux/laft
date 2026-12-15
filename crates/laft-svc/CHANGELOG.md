
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(svc)* Run the built-in early boot steps - ([8490cff](https://github.com/laft-linux/laft/commit/8490cff477d6a40b1e36cd6550ff2b8f5db5eb46))
- *(svc)* Apply a reconciliation plan to runit - ([e7901fa](https://github.com/laft-linux/laft/commit/e7901faca403b9c4c7fe6f2d5f8a111484b16135))
- *(svc)* Add the service launcher - ([8521606](https://github.com/laft-linux/laft/commit/85216068c9086cfdf5b4d611ab1510b1df8ea95a))
- *(svc)* Plan live reconciliation between generations - ([07152d1](https://github.com/laft-linux/laft/commit/07152d189e4754071147b9c316f42e00c5f4c44f))
- *(svc)* Render services, stages and entry links for runit - ([4a2e547](https://github.com/laft-linux/laft/commit/4a2e547121ae9d4f9ace6ed9ec7e836afdfa2642))
- *(svc)* Add the service model, validation and spec files - ([b55a552](https://github.com/laft-linux/laft/commit/b55a552fd00c92b2851e0cc7ef8220219f800ac2))

### 🐛 Bug Fixes

- *(activate)* Reconcile services in the initial mount namespace - ([e8fee46](https://github.com/laft-linux/laft/commit/e8fee46393d3592600880ade78109d935b274f7b))
- *(config)* Give the clock service a state directory - ([10c694d](https://github.com/laft-linux/laft/commit/10c694d420a36c6a30a7d3034c19baad4bb49bf5))
- *(laft)* Print the restart policy of svc show as Stav spells it - ([43c9d9f](https://github.com/laft-linux/laft/commit/43c9d9f9b53251bef73651e04449b09de2af84d7))
- *(svc)* Refuse to start a service that cannot lead a session - ([d1e204c](https://github.com/laft-linux/laft/commit/d1e204cbe7ba7e9771fb0de092640f43a5380a3f))
- *(svc)* Start supervised services in a session of their own - ([95aadb5](https://github.com/laft-linux/laft/commit/95aadb5714e507a3226fdcc2e5e0f76ada694e2b))
- *(svc)* Order gettys after turnstiled only when it is enabled - ([385b662](https://github.com/laft-linux/laft/commit/385b662cee652f8a62539c05cbca6fd1efba7fe8))
- *(svc)* Send stderr of console services to the console - ([4a51eed](https://github.com/laft-linux/laft/commit/4a51eedaf9ddfd297ff2c596c212785faf6abbdf))
- *(svc)* Wait for each service from its own start - ([89abd76](https://github.com/laft-linux/laft/commit/89abd765a03bfac5d74939e43671fb3231edf0e2))
- *(svc)* Bound the wait for an exiting early service - ([c4d8ae3](https://github.com/laft-linux/laft/commit/c4d8ae3c249e3314a55a123f44883cba9703575f))
- *(svc)* Tell an exiting detached start from an executed one - ([e6d572c](https://github.com/laft-linux/laft/commit/e6d572c6b94ec4a648fc60a649edc0ed74c5843f))
- *(svc)* Read ready in the form an evaluated config takes - ([3a68144](https://github.com/laft-linux/laft/commit/3a68144c2e32bffcb997e909efb2f7e983871f3d))
- *(svc)* Reject a shared directory declared with another mode - ([4167040](https://github.com/laft-linux/laft/commit/416704034c82fd1980b61e7c99e69e393a48c8f3))
- *(svc)* Hash specs the same way when rendering and loading - ([a56c22a](https://github.com/laft-linux/laft/commit/a56c22a052a1e774fd79050f1205d6b0c7575ba7))
- *(svc)* Name gettys of serial terminals in lowercase - ([45bbf15](https://github.com/laft-linux/laft/commit/45bbf157d7520f9074975769b7f1f3a19318a3d2))
- *(svc)* Never wait less than the default at shutdown - ([e1bf27e](https://github.com/laft-linux/laft/commit/e1bf27ede4287529d03121895196d3cc7b69bd13))
- *(svc)* Write rendered entries through one shared writer - ([66c917b](https://github.com/laft-linux/laft/commit/66c917b330184a004c3a2cb071540a3efe69f1c7))
- *(svc)* Refuse dot components in launcher directory paths - ([2dd5bc3](https://github.com/laft-linux/laft/commit/2dd5bc356866e58c748b8e4e6720da8c6534352a))
- *(svc)* Reject environment entries a program cannot receive - ([d161076](https://github.com/laft-linux/laft/commit/d1610762e7c3ae7d134325eb742f56a7f5b2bbad))
- *(svc)* Restore the launcher's limits after starting a command - ([369cede](https://github.com/laft-linux/laft/commit/369cede5d3d7adc9c28efefda636a4988f89eafc))
- *(svc)* Apply declared groups to services that run as root - ([a743661](https://github.com/laft-linux/laft/commit/a7436615ea490b019dc1b844da057c991038361c))
- *(svc)* Honor restart never over the reserved exit statuses - ([16a7ee4](https://github.com/laft-linux/laft/commit/16a7ee482ebc40c6e23c8e2123669b17fe93c576))
- *(svc)* Keep early services out of live stops and starts - ([7eab541](https://github.com/laft-linux/laft/commit/7eab54175c5493dd352bbf04d6c99e19aa24b721))
- *(svc)* Kill a readiness check that outlives the timeout - ([cfa0b39](https://github.com/laft-linux/laft/commit/cfa0b3929c385a9c41befb1f9614a8a4999b3662))
- *(svc)* Mark an early immediate service ready only after exec - ([a6baca6](https://github.com/laft-linux/laft/commit/a6baca6f8b1e3db8571dc3f01e6ba24c6929486f))
- *(svc)* Never signal a process through a stale early pid file - ([20e7047](https://github.com/laft-linux/laft/commit/20e70474d7814cc80af2893ed15e72e076fcab82))
- *(svc)* Always mark early ready after the early oneshots - ([8fd4fea](https://github.com/laft-linux/laft/commit/8fd4fea35a43aa1c4bfe0985f4e0d3ee5d6eb4ab))
- *(svc)* Stop supervised services with their stop signal - ([959916d](https://github.com/laft-linux/laft/commit/959916d76eb2d821580a18127e23175a53fb8746))
- *(svc)* Take runit's finish arguments and derive the service dir - ([0f717eb](https://github.com/laft-linux/laft/commit/0f717eb269621e4345c83a93e835cdd2c49a27a5))

### 🚜 Refactor

- *(svc)* Declare the standard services only in base.stav - ([9c41116](https://github.com/laft-linux/laft/commit/9c41116ea8102f995a28fabe9b47c4a8d3c5e83b))

### 📚 Documentation

- *(svc)* Document notify readiness and account parsing exactly - ([901887d](https://github.com/laft-linux/laft/commit/901887daa4cdce2885554eee483349e68f77b1cf))
- *(svc)* Explain why per-thread privilege drops are sound - ([1bc0e57](https://github.com/laft-linux/laft/commit/1bc0e578d820393364ec535bfcb07b3ea1fc2cb0))

### 🧪 Testing

- *(svc)* Drive Launcher::exec for a longrun in a child process - ([ac201f3](https://github.com/laft-linux/laft/commit/ac201f382ee42b845d70541e600e7e40c500781e))
- *(svc)* Assert the outcome of finishing a failed oneshot - ([ea6d044](https://github.com/laft-linux/laft/commit/ea6d044503fb828f75cba7edce273bff2c0aa45e))
- *(svc)* Serialize launcher tests that share the umask - ([8ac9ef3](https://github.com/laft-linux/laft/commit/8ac9ef34b64caf67b54a5fda7276be24c575c6a5))
- Write stand-in programs from a child process - ([f503eaf](https://github.com/laft-linux/laft/commit/f503eafe2ac748e9a51597c0f144d960caec8f48))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
