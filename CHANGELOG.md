# Changelog
All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Release Please owns routine version and changelog updates through a reviewable
release pull request.























## [4.0.1](https://github.com/calmcacil/sonarr-anime-bridge/compare/v4.0.0...v4.0.1) (2026-12-28)


### Documentation

* clean up post-Rust cutover documentation ([#201](https://github.com/calmcacil/sonarr-anime-bridge/issues/201)) ([a315de7](https://github.com/calmcacil/sonarr-anime-bridge/commit/a315de7f499dde4bea0f644f5724404c2d01cfc0))


### Build System

* **deps:** Bump the "weekly-dependencies" group with 2 updates across multiple ecosystems ([#204](https://github.com/calmcacil/sonarr-anime-bridge/issues/204)) ([551bfb7](https://github.com/calmcacil/sonarr-anime-bridge/commit/551bfb73f821a5d3cd0a505deb0214217ac6c2f6))

## [4.0.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.2.1...v4.0.0) (2026-12-19)


### ⚠ BREAKING CHANGES

* v4 replaces the Go service and build toolchain with native Rust. Follow the [v3 to v4 migration guide](https://github.com/calmcacil/sonarr-anime-bridge/blob/main/docs/MIGRATION.md) before switching images.

### Features

* replace the Go bridge with a native Rust server ([#199](https://github.com/calmcacil/sonarr-anime-bridge/issues/199)) ([49c47b2](https://github.com/calmcacil/sonarr-anime-bridge/commit/49c47b2a2dd302ec8665bcf3f7f5eaede26a18fa))

## [3.2.1](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.2.0...v3.2.1) (2026-12-12)


### Build System

* **deps:** bump modernc.org/sqlite from 1.63.0 to 1.64.0 in the go-minor-and-patch group ([#194](https://github.com/calmcacil/sonarr-anime-bridge/issues/194)) ([1122c5e](https://github.com/calmcacil/sonarr-anime-bridge/commit/1122c5edfffd4268d6a88857b548a6f1aa1b53d3))
* **deps:** Bump the "weekly-dependencies" group with 2 updates across multiple ecosystems ([#198](https://github.com/calmcacil/sonarr-anime-bridge/issues/198)) ([7e217f0](https://github.com/calmcacil/sonarr-anime-bridge/commit/7e217f0537e6bd959792f31031caab1266baff75))


### Continuous Integration

* **deps:** bump the actions-minor-and-patch group with 2 updates ([#191](https://github.com/calmcacil/sonarr-anime-bridge/issues/191)) ([37f6b80](https://github.com/calmcacil/sonarr-anime-bridge/commit/37f6b801090774340864f290e451cedab4f8d71d))


### Miscellaneous Chores

* **deps:** assign dependency update PRs to calmcacil ([#193](https://github.com/calmcacil/sonarr-anime-bridge/issues/193)) ([29b4b92](https://github.com/calmcacil/sonarr-anime-bridge/commit/29b4b92b273bcc4c27ac70f65ba913460dee54c7))
* **deps:** bundle weekly Dependabot updates ([#196](https://github.com/calmcacil/sonarr-anime-bridge/issues/196)) ([fdee309](https://github.com/calmcacil/sonarr-anime-bridge/commit/fdee3090cc36dcf355b7122c63158b8539d8b3c1))
* **deps:** expand Dependabot coverage and retire Renovate ([#197](https://github.com/calmcacil/sonarr-anime-bridge/issues/197)) ([8718abc](https://github.com/calmcacil/sonarr-anime-bridge/commit/8718abc1dadde5391e86b4aa32abac06a5cf6c95))
* **tools:** update mise minor and patch updates ([#192](https://github.com/calmcacil/sonarr-anime-bridge/issues/192)) ([72770c9](https://github.com/calmcacil/sonarr-anime-bridge/commit/72770c9a6d52e942c69e31bf8ab1d96ae2a803cd))

## [3.2.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.1.0...v3.2.0) (2026-12-01)


### Features

* cache native regression inputs on the submitting machine ([#186](https://github.com/calmcacil/sonarr-anime-bridge/issues/186)) ([2c3c472](https://github.com/calmcacil/sonarr-anime-bridge/commit/2c3c472f9a75f1f25c04339a41ee6ff633d9be00))


### Documentation

* require pull requests for protected main ([#185](https://github.com/calmcacil/sonarr-anime-bridge/issues/185)) ([59c54ac](https://github.com/calmcacil/sonarr-anime-bridge/commit/59c54ac304d0b325b225611e543c0ff8b3b016a7))
* simplify guides and align feature contracts with v3.1 ([#184](https://github.com/calmcacil/sonarr-anime-bridge/issues/184)) ([11fde85](https://github.com/calmcacil/sonarr-anime-bridge/commit/11fde8596e13f8be85860a6a901f250240bee56d))


### Build System

* **deps:** bump the go-minor-and-patch group with 2 updates ([#187](https://github.com/calmcacil/sonarr-anime-bridge/issues/187)) ([a8ea1f0](https://github.com/calmcacil/sonarr-anime-bridge/commit/a8ea1f08d118bf0a71a0fb31823911db8915aed6))


### Continuous Integration

* **deps:** bump the actions-minor-and-patch group with 5 updates ([#189](https://github.com/calmcacil/sonarr-anime-bridge/issues/189)) ([e25a5cb](https://github.com/calmcacil/sonarr-anime-bridge/commit/e25a5cbcfb5e7c28c31eb60fb81becfac1ba07b8))


### Miscellaneous Chores

* **tools:** update dependency gh to v2.106.0 ([#188](https://github.com/calmcacil/sonarr-anime-bridge/issues/188)) ([08e1cd5](https://github.com/calmcacil/sonarr-anime-bridge/commit/08e1cd572783f7489b403fc28e2bff269fc84d26))

## [3.1.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.0.5...v3.1.0) (2026-11-23)


### Features

* add per-list anime country filtering ([#181](https://github.com/calmcacil/sonarr-anime-bridge/issues/181)) ([3f5336b](https://github.com/calmcacil/sonarr-anime-bridge/commit/3f5336b71c4cb5a78fef55277af131fbeb52a916))


### Miscellaneous Chores

* simplify Go verification around native regression ([#183](https://github.com/calmcacil/sonarr-anime-bridge/issues/183)) ([28a7280](https://github.com/calmcacil/sonarr-anime-bridge/commit/28a728073ffed3548a59ab09f589605f44e3c946))

## [3.0.5](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.0.4...v3.0.5) (2026-11-19)


### Bug Fixes

* **deps:** refresh dependencies and patch Go HTTP security ([#178](https://github.com/calmcacil/sonarr-anime-bridge/issues/178)) ([0c68374](https://github.com/calmcacil/sonarr-anime-bridge/commit/0c68374cccb8c98b16f6ef56317af8e2b6b5f074))


### Build System

* **deps:** bump github.com/klauspost/compress from 1.20.3 to 1.20.4 in the go-minor-and-patch group across 1 directory ([#180](https://github.com/calmcacil/sonarr-anime-bridge/issues/180)) ([57823ad](https://github.com/calmcacil/sonarr-anime-bridge/commit/57823adda473881206f537cb07dc865d30f397f2))

## [3.0.4](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.0.3...v3.0.4) (2026-11-11)


### Build System

* **deps:** bump modernc.org/sqlite from 1.61.0 to 1.61.1 in the go-minor-and-patch group ([#171](https://github.com/calmcacil/sonarr-anime-bridge/issues/171)) ([36c2f92](https://github.com/calmcacil/sonarr-anime-bridge/commit/36c2f925de2b8ad8972ca35a95815f61d3fbca0e))

## [3.0.3](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.0.2...v3.0.3) (2026-11-02)


### Build System

* add Dependabot cooldowns ([#169](https://github.com/calmcacil/sonarr-anime-bridge/issues/169)) ([0cfa5c7](https://github.com/calmcacil/sonarr-anime-bridge/commit/0cfa5c7815ddfb7203673691c9e82215e154bdab))
* **deps:** bump distroless/static-debian13 from `18f4cc2` to `25ac8f0` ([#168](https://github.com/calmcacil/sonarr-anime-bridge/issues/168)) ([2fe7d3d](https://github.com/calmcacil/sonarr-anime-bridge/commit/2fe7d3d1d87e4d6a3ad26cb32f45d22e38581413))
* **deps:** bump golang from `b8c9b82` to `d200d2d` ([#167](https://github.com/calmcacil/sonarr-anime-bridge/issues/167)) ([3928f54](https://github.com/calmcacil/sonarr-anime-bridge/commit/3928f54eae1059227f62674989111558ae035552))

## [3.0.2](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.0.1...v3.0.2) (2026-10-28)


### Build System

* **deps:** bump distroless/static-debian13 from `e2e927e` to `18f4cc2` ([#164](https://github.com/calmcacil/sonarr-anime-bridge/issues/164)) ([4cbf72b](https://github.com/calmcacil/sonarr-anime-bridge/commit/4cbf72bc8cce97a6ff5a3b812ef5cfbd7bf47805))
* **deps:** bump golang from `f2c872b` to `b8c9b82` ([#165](https://github.com/calmcacil/sonarr-anime-bridge/issues/165)) ([d7b5005](https://github.com/calmcacil/sonarr-anime-bridge/commit/d7b5005ca85b2362e8b96746a7d9c5184686a86b))
* **deps:** bump modernc.org/sqlite from 1.60.1 to 1.61.0 in the go-minor-and-patch group ([#160](https://github.com/calmcacil/sonarr-anime-bridge/issues/160)) ([3055038](https://github.com/calmcacil/sonarr-anime-bridge/commit/30550381e729a1cd56a647d8c50bc646eadcd6ed))


### Continuous Integration

* **deps:** bump actions/upload-artifact from 4.6.2 to 7.0.2 ([#163](https://github.com/calmcacil/sonarr-anime-bridge/issues/163)) ([24e68dc](https://github.com/calmcacil/sonarr-anime-bridge/commit/24e68dc2aed02400fb56279c708eb1f3b2cb8afa))
* **deps:** bump the actions-minor-and-patch group with 4 updates ([#162](https://github.com/calmcacil/sonarr-anime-bridge/issues/162)) ([4a9b62c](https://github.com/calmcacil/sonarr-anime-bridge/commit/4a9b62cf78a20a6afea9c61c657a751eca7565b4))


### Miscellaneous Chores

* **tools:** update mise minor and patch updates ([#161](https://github.com/calmcacil/sonarr-anime-bridge/issues/161)) ([f794043](https://github.com/calmcacil/sonarr-anime-bridge/commit/f7940437aae7de711b09d2c4361bb7badf21bd15))

## [3.0.1](https://github.com/calmcacil/sonarr-anime-bridge/compare/v3.0.0...v3.0.1) (2026-10-21)


### Bug Fixes

* **build:** update Go to 1.27.3 for certificate security ([#155](https://github.com/calmcacil/sonarr-anime-bridge/issues/155)) ([700b334](https://github.com/calmcacil/sonarr-anime-bridge/commit/700b3341cb046fb6937fbe9b2432bdf9f7424872))
* correct mapping refresh and rootless runtime validation ([#157](https://github.com/calmcacil/sonarr-anime-bridge/issues/157)) ([c71e9ca](https://github.com/calmcacil/sonarr-anime-bridge/commit/c71e9ca901c229c3b301868dcd71830f81af9dd4))
* **tools:** repair Python pin and validate mise updates in CI ([#158](https://github.com/calmcacil/sonarr-anime-bridge/issues/158)) ([56ea182](https://github.com/calmcacil/sonarr-anime-bridge/commit/56ea182ff9fcd205ce61e53f8b20185650512a71))


### Build System

* **deps:** bump github.com/klauspost/compress from 1.20.1 to 1.20.3 in the go-minor-and-patch group ([#151](https://github.com/calmcacil/sonarr-anime-bridge/issues/151)) ([88099bb](https://github.com/calmcacil/sonarr-anime-bridge/commit/88099bbcecacdca83067d2e5c35c8cffef98ec86))


### Continuous Integration

* **deps:** bump the actions-minor-and-patch group with 2 updates ([#148](https://github.com/calmcacil/sonarr-anime-bridge/issues/148)) ([3562b80](https://github.com/calmcacil/sonarr-anime-bridge/commit/3562b803ff46b8f6ded439ac76553406c8d6d4c6))
* **deps:** bump the actions-minor-and-patch group with 3 updates ([#153](https://github.com/calmcacil/sonarr-anime-bridge/issues/153)) ([79ea14c](https://github.com/calmcacil/sonarr-anime-bridge/commit/79ea14c0fe369749a6a03c963a103fa76560baa0))
* speed up container runtime checks ([#159](https://github.com/calmcacil/sonarr-anime-bridge/issues/159)) ([96c7be9](https://github.com/calmcacil/sonarr-anime-bridge/commit/96c7be9fccfa6b6805d77ab5b91cc40293dbb48e))


### Miscellaneous Chores

* **deps:** bump Go toolchain from 1.27.1 to 1.27.3 and ([e6da7ef](https://github.com/calmcacil/sonarr-anime-bridge/commit/e6da7ef7691bc062d32a056f53ab9e626e2be7a6))
* **deps:** disable renovate dependency dashboard ([#154](https://github.com/calmcacil/sonarr-anime-bridge/issues/154)) ([952bfa1](https://github.com/calmcacil/sonarr-anime-bridge/commit/952bfa1b6c8fad7c5d9319526346c24dd21243bd))
* **tools:** pin local runtimes with mise and Renovate ([#149](https://github.com/calmcacil/sonarr-anime-bridge/issues/149)) ([df9b72e](https://github.com/calmcacil/sonarr-anime-bridge/commit/df9b72e4bc5a13bec0d3963f738980e4e0d5e83e))
* **tools:** update mise minor and patch updates ([#152](https://github.com/calmcacil/sonarr-anime-bridge/issues/152)) ([e6da7ef](https://github.com/calmcacil/sonarr-anime-bridge/commit/e6da7ef7691bc062d32a056f53ab9e626e2be7a6))

## [3.0.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.16.0...v3.0.0) (2026-10-11)


### ⚠ BREAKING CHANGES

* Existing deployments must adapt to updated runtime restrictions: provision writable data storage for the non-root identity, use a read-only container root, drop capabilities, prevent privilege escalation, and coordinate a 30-second container stop grace with a longer supervisor timeout. Keep existing persistent data and verify storage access before upgrading; image rollback does not restore data.

### Features

* support hardened rootless deployment and bounded shutdown ([bef5987](https://github.com/calmcacil/sonarr-anime-bridge/commit/bef598794a19c01271b78af57a4cb1d5ec04bce3))


### Build System

* isolate production inputs and reuse Go compilation ([#145](https://github.com/calmcacil/sonarr-anime-bridge/issues/145)) ([211046e](https://github.com/calmcacil/sonarr-anime-bridge/commit/211046ecca8e36ac06b708112a0423879ec29bc2))

## [2.16.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.15.2...v2.16.0) (2026-10-11)


### Features

* **cache:** reuse decoded years and coalesce refresh tasks ([#139](https://github.com/calmcacil/sonarr-anime-bridge/issues/139)) ([2bf5c2b](https://github.com/calmcacil/sonarr-anime-bridge/commit/2bf5c2be9c9a0092bb5a142979923e85dcb59e00))


### Performance Improvements

* **anilist:** batch year pages with shared request pacing ([#144](https://github.com/calmcacil/sonarr-anime-bridge/issues/144)) ([636352a](https://github.com/calmcacil/sonarr-anime-bridge/commit/636352a3ad1835bf1b98ad848ab5a559a38f00e3))
* **mapping:** reuse verified unchanged mappings ([#141](https://github.com/calmcacil/sonarr-anime-bridge/issues/141)) ([deb5dbe](https://github.com/calmcacil/sonarr-anime-bridge/commit/deb5dbea36f1f7ecb93b9c4b02f45a9750489cae))
* **mapping:** stream changed mapping JSON ([#142](https://github.com/calmcacil/sonarr-anime-bridge/issues/142)) ([95e5e6a](https://github.com/calmcacil/sonarr-anime-bridge/commit/95e5e6a5233f18bd2505808385682eb2dd33b0e0))


### Documentation

* specify cache and mapping optimizations ([#136](https://github.com/calmcacil/sonarr-anime-bridge/issues/136)) ([53ca7ec](https://github.com/calmcacil/sonarr-anime-bridge/commit/53ca7ecfe5e3f06e4165dcb37b1c08f4195a4311))


### Tests

* make native regression reproducible without containers ([#143](https://github.com/calmcacil/sonarr-anime-bridge/issues/143)) ([89bfe4e](https://github.com/calmcacil/sonarr-anime-bridge/commit/89bfe4eae662e4564162760076f9cab067d2bb0f))

## [2.15.2](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.15.1...v2.15.2) (2026-10-11)


### Bug Fixes

* **build:** update Go to 1.27.2 for security fixes ([#137](https://github.com/calmcacil/sonarr-anime-bridge/issues/137)) ([aa8debc](https://github.com/calmcacil/sonarr-anime-bridge/commit/aa8debce627c9faebecf2f1930d492b72ce3d7a2))

## [2.15.1](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.15.0...v2.15.1) (2026-10-08)


### Build System

* **deps:** bump the go-minor-and-patch group with 2 updates ([#134](https://github.com/calmcacil/sonarr-anime-bridge/issues/134)) ([8e5c7bd](https://github.com/calmcacil/sonarr-anime-bridge/commit/8e5c7bda0aa4b44b7ff28442a42cb05ca8cb5de9))

## [2.15.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.7...v2.15.0) (2026-09-30)


### Features

* **logging:** clarify bridge task lifecycle and outcomes ([#132](https://github.com/calmcacil/sonarr-anime-bridge/issues/132)) ([4ba9445](https://github.com/calmcacil/sonarr-anime-bridge/commit/4ba944537297592814e07924d245e670c55b47d9))


### Continuous Integration

* avoid redundant validation and no-op releases ([#131](https://github.com/calmcacil/sonarr-anime-bridge/issues/131)) ([dd40b7e](https://github.com/calmcacil/sonarr-anime-bridge/commit/dd40b7e3ce551129a94e07d5dda6b8b03555b8a0))

## [2.14.7](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.6...v2.14.7) (2026-09-30)


### Performance Improvements

* streamline cached lists and harden upstream handling ([#129](https://github.com/calmcacil/sonarr-anime-bridge/issues/129)) ([82ea31c](https://github.com/calmcacil/sonarr-anime-bridge/commit/82ea31cdd3a94b7c95138a850235b91699a88599))

## [2.14.6](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.5...v2.14.6) (2026-09-30)


### Bug Fixes

* **ci:** accelerate checks and harden release publication ([#128](https://github.com/calmcacil/sonarr-anime-bridge/issues/128)) ([25c5bbf](https://github.com/calmcacil/sonarr-anime-bridge/commit/25c5bbfa183582d257f1ed6eea7f1a2af78ae8eb))


### Miscellaneous Chores

* **licenses:** complete dependency notices ([#126](https://github.com/calmcacil/sonarr-anime-bridge/issues/126)) ([84313e8](https://github.com/calmcacil/sonarr-anime-bridge/commit/84313e81384d20f28487515897e117592f680d6d))

## [2.14.5](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.4...v2.14.5) (2026-09-28)


### Code Refactoring

* remove dead code and consolidate duplicated tests ([#124](https://github.com/calmcacil/sonarr-anime-bridge/issues/124)) ([24a6f7b](https://github.com/calmcacil/sonarr-anime-bridge/commit/24a6f7b5187e11370274e7bce9ecabcd43e42d28))

## [2.14.4](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.3...v2.14.4) (2026-09-28)


### Bug Fixes

* **cache:** preserve retention and bound refresh retries ([#122](https://github.com/calmcacil/sonarr-anime-bridge/issues/122)) ([169827a](https://github.com/calmcacil/sonarr-anime-bridge/commit/169827a6a6ca8c24acb864a95e47ad73b5946f80))


### Continuous Integration

* **deps:** bump the actions-minor-and-patch group with 2 updates ([#120](https://github.com/calmcacil/sonarr-anime-bridge/issues/120)) ([d6c6d8b](https://github.com/calmcacil/sonarr-anime-bridge/commit/d6c6d8b16cb94bf4552f34a1cc074c636b3bc371))

## [2.14.3](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.2...v2.14.3) (2026-09-27)


### Continuous Integration

* **deps:** bump the actions-minor-and-patch group with 2 updates ([#117](https://github.com/calmcacil/sonarr-anime-bridge/issues/117)) ([b6c0854](https://github.com/calmcacil/sonarr-anime-bridge/commit/b6c0854f9f6c3d94f176337f809ae678c2ee2d41))

## [2.14.2](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.1...v2.14.2) (2026-09-17)


### Continuous Integration

* **deps:** bump the actions-minor-and-patch group across 1 directory with 2 updates ([#115](https://github.com/calmcacil/sonarr-anime-bridge/issues/115)) ([b471e45](https://github.com/calmcacil/sonarr-anime-bridge/commit/b471e4555abb973f89930f66ef6391d888555bc5))

## [2.14.1](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.14.0...v2.14.1) (2026-09-17)


### Bug Fixes

* **deps:** update dependencies and Go tooling ([#113](https://github.com/calmcacil/sonarr-anime-bridge/issues/113)) ([ad6a6ad](https://github.com/calmcacil/sonarr-anime-bridge/commit/ad6a6ad6f1e8761e617d60bfe0b6a4204238df7f))

## [2.14.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.13.2...v2.14.0) (2026-08-26)


### Features

* **logging:** improve request and mapping visibility ([#106](https://github.com/calmcacil/sonarr-anime-bridge/issues/106)) ([83451fd](https://github.com/calmcacil/sonarr-anime-bridge/commit/83451fdb3fdebd717e1e1ac57fbde91d07dec5cd))

## [2.13.2](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.13.1...v2.13.2) (2026-08-26)


### Bug Fixes

* **release:** include all changes in release notes ([#103](https://github.com/calmcacil/sonarr-anime-bridge/issues/103)) ([b5ff709](https://github.com/calmcacil/sonarr-anime-bridge/commit/b5ff709f7108f06dce656b5e103fc2d8ab9158ac))


### Documentation

* complete 2.13.1 changelog ([#102](https://github.com/calmcacil/sonarr-anime-bridge/issues/102)) ([dacb156](https://github.com/calmcacil/sonarr-anime-bridge/commit/dacb156f476485522a30811ed19a2f1f0d22423d))

## [2.13.1](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.13.0...v2.13.1) (2026-08-26)


### Bug Fixes

* **ci:** restore Dependabot actions group ([#98](https://github.com/calmcacil/sonarr-anime-bridge/issues/98)) ([56e4e6b](https://github.com/calmcacil/sonarr-anime-bridge/commit/56e4e6b38eb59bddf9e8e809e2c47df13cdcae0b))

### Build System

* consolidate upstream updates and upgrade to Go 1.27.0 ([#101](https://github.com/calmcacil/sonarr-anime-bridge/issues/101)) ([a2b3285](https://github.com/calmcacil/sonarr-anime-bridge/commit/a2b32855574b00948a779c660c88424e8a092716))

### Miscellaneous Chores

* align repository engineering standards ([#97](https://github.com/calmcacil/sonarr-anime-bridge/issues/97)) ([5af3ba4](https://github.com/calmcacil/sonarr-anime-bridge/commit/5af3ba485ca68d3f67eb17a7ef17a70287b43701))

## [2.13.0](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.12.4...v2.13.0) (2026-08-21)


### Features

* add operator health diagnostics and runtime smoke ([#92](https://github.com/calmcacil/sonarr-anime-bridge/issues/92)) ([412c19c](https://github.com/calmcacil/sonarr-anime-bridge/commit/412c19c7a88b7692185933addb2eef76c7be0f06))

## [2.12.4](https://github.com/calmcacil/sonarr-anime-bridge/compare/v2.12.3...v2.12.4) (2026-07-15)


### Bug Fixes

* harden CI and release automation ([#81](https://github.com/calmcacil/sonarr-anime-bridge/issues/81)) ([a3148c3](https://github.com/calmcacil/sonarr-anime-bridge/commit/a3148c3a4a724d1bf0fd0816db1e77124ca892cf))

## [2.12.3] — 2026-07-06

### Fixed
track request background fetches

## [2.12.2] — 2026-07-06

### Fixed
clean up scheduler resolver lifecycle

## [2.12.1] — 2026-07-06

### Fixed
improve resolver resilience and operational logging

### Documentation
document Docker image update strategy
update CHANGELOG for v2.12.0 details

### Miscellaneous
ignore cortexkit cache

## [2.12.0] — 2026-07-06

### Added
use rootless distroless runtime (#73)

### Fixed
fail fast for unreadable data directories (#73)

### Miscellaneous
remove avoidable lint suppressions (#73)

## [2.11.5] — 2026-07-05

### Fixed
retry sqlite cache reads and startup (#66)

## [2.11.4] — 2026-07-04

### Fixed
harden sqlite cache writes (#65)

## [2.11.3] — 2026-07-04

### Fixed
prevent stale publish releases (#63)

### Miscellaneous
bump the go-modules group with 2 updates (#62)
bump alpine from 3.21 to 3.24 in the docker-images group (#60)
bump the github-actions group with 4 updates (#61)

### Changed
harden workflow dependency management (#59)

## [2.11.2] — 2026-06-29

### Fixed
defer config logging until after logger setup (#57)

## [2.11.1] — 2026-06-29

### Fixed
add missing type fields to startup and config logs (#56)

## [2.11.0] — 2026-06-29

### Added
standardize structured log types across all packages (#55)

## [2.10.0] — 2026-06-29

### Added
log newly mapped shows per season/year context (#52) (#54)

### Documentation
align markdown with current service behavior (#49)

### Changed
optimize CI performance — concurrency, fast PR path, trusted publish, Docker caching (#50)

## [2.9.4] — 2026-06-28

### Fixed
address audit correctness findings (#48)

## [2.9.3] — 2026-06-28

### Fixed
resolve audit findings (#47)

## [2.9.2] — 2026-06-27

### Fixed
global refactor audit remediation — context, lifecycle, release, and test hardening (#44)

## [2.9.1] — 2026-06-21

### Fixed
harden cache lifecycle and request handling

### Documentation
update specs to match implementation
update specs to match implementation

## [2.9.0] — 2026-06-10

### Added
add pre-commit hooks with lint, build, test, markdownlint, and conventional commit enforcement
add pre-commit hooks with lint, build, test, markdownlint, and conventional commit enforcement

## [2.8.0] — 2026-06-10

### Added
add trigger context to year_cached log entries
add trigger context to year_cached log entries

## [2.7.6] — 2026-06-09

### Fixed
eliminate SQLITE_BUSY errors with debounced last_hit, retry, and startup recovery

## [2.7.5] — 2026-06-09

### Fixed
resolve verified issues from code review (issue #31)

## [2.7.4] — 2026-06-09

### Fixed
set PRAGMA busy_timeout to prevent SQLITE_BUSY on last_hit updates (#34)

## [2.7.3] — 2026-06-09

### Fixed
compute semver Docker tags from version output instead of tag event

## [2.7.2] — 2026-06-09

### Fixed
add major-version Docker tags and delete v0.1.0 GHCR image (#33)

### Documentation
fix issues found in review
add PREFLIGHT_TEST.md and REGRESSION_TESTS.md, update AGENTS.md (#32)
add container flow documentation (#30)

### Miscellaneous
clean up blank lines in CHANGELOG header

## [2.7.1] — 2026-06-08
### Fixed
start HTTP listener before prewarm (#29)
## [2.7.0] — 2026-06-08
### Added
skip prewarm when cache is fresh (#28)
## [2.6.3] — 2026-06-08
### Fixed
wait on in-flight fetch instead of returning immediately (#27)
## [2.6.2] — 2026-06-08
### Fixed
wait for backfill instead of returning empty response (#26)
skip CI publish for docs-only changes (#24)
## [2.6.1] — 2026-06-08
### Fixed
include winter overflow shows in season=ALL responses (#25)
### Documentation
sync specs to current year-cache architecture, simplify, fix stale references
## [2.6.0] — 2026-06-08
### Changed
year-cache with on-the-fly filtering and resolution (#22)
simplify cache API, remove dead code, add native regression test
## [2.5.0] — 2026-06-08
### Added
richer pipeline logging with per-stage counts and timing (#20)
## [2.4.2] — 2026-06-08
### Fixed
also check filter_future_enabled in GetWithVersion handler path (#19)
## [2.4.1] — 2026-06-08
### Fixed
refresh cached entries when filter_future_enabled changes (#18)
### Miscellaneous
fix stale sonarr-anilist-bridge references in User-Agent header
## [2.4.0] — 2026-06-08
### Added
add FILTER_FUTURE_ENABLED toggle to control 3-month-ahead filtering (#17)
## [2.3.0] — 2026-06-08
### Added
add cache robustness fixes — db.Ping, index, placeholder/JSON validation, and VACUUM (#16)
## [2.2.0] — 2026-06-08
### Added
cache uplift — AniList raw cache, mapping versioning, periodic stats, integration tests (#15)
## [2.1.0] — 2026-06-08
### Added
add cache entry count to startup logs (#12)
## [2.0.0] — 2026-06-08
### Changed
simplify config env vars, remove 8 rarely-needed flags (#11)
## [1.1.0] — 2026-06-08
### Added
enable ONA format by default (#9)
## [1.0.8] — 2026-06-08
### Miscellaneous
improve CI, testing, Docker, and code organization (#7)
## [1.0.7] — 2026-06-06
### Fixed
apply architecture review findings — concurrency hardening, shutdown lifecycle, config validation, entrypoint safety
## [1.0.6] — 2026-06-05
### Fixed
propagate fetch errors, add HEALTHCHECK, harden input validation
## [1.0.5] — 2026-06-05
### Fixed
resolve all code review findings (#4)
### Documentation
sync README and specs to current architecture
add project AGENTS.md with PR regression check instructions
## [1.0.4] — 2026-06-05
### Fixed
strip git log prefix and tags in CHANGELOG generator
### Miscellaneous
rename repo to sonarr-anime-bridge
## [1.0.3] — 2026-06-05
## [1.0.2] — 2026-06-05
## [1.0.0] — 2026-06-05
### Added
- **AniBridge data source** (`internal/mapping/anibridge.go`):
  Replaced `shinkro/community-mapping` (YAML, ~3,387 MAL→TVDB entries) with
  `anibridge/anibridge-mappings` (zstd-compressed JSON, ~8,900 MAL→TVDB +
  ~9,100 AniList→TVDB entries). Shows without a MAL cross-reference are now
  resolved via AniList fallback — recovering ~47 previously-unresolvable
  shows across 18 years of data.
- **Conditional HTTP caching**: The anibridge mapping is persisted in a
  sidecar metadata file with ETag/MD5 tracking. On startup or refresh, a
  HEAD request checks the upstream ETag — a `304 Not Modified` skips the
  ~8 MB download entirely.
- **Background mapping refresh**: The in-memory mapping is checked for
  updates every hour. When changes are detected, the mapping is swapped
  atomically (`sync/atomic.Pointer`) without blocking lookups. Each refresh
  logs a diff: `Updated anibridge database, 12 new, 3 removals, 18091 total`.
- **PUID/PGID support** (`entrypoint.sh`): Drops privileges at runtime
  using `su-exec`. The entrypoint creates a user/group matching the
  provided UID/GID (default `1000:1000`), chowns `/data`, and runs the
  server as that user.
- **Clean `docker-compose.yml`**: Removed hardcoded default overrides
  that would silently break in future years (e.g. `PREWARM_YEARS=2026`).
  Documented available env vars as commented examples.
### Changed
- **Go dependency**: `gopkg.in/yaml.v3` removed (no longer needed),
  `github.com/klauspost/compress/zstd` added for mapping decompression.
- **Config env vars**: New `ALG_ANIBRIDGE_MAPPING_PATH`,
  `ALG_ANIBRIDGE_REFRESH_DAYS`, `ALG_ANIBRIDGE_URL`.
- **NOTICE**: Updated attribution from `shinkro/community-mapping` to
  `anibridge/anibridge-mappings`.
### Removed
- `internal/mapping/community.go` — old shinkro YAML loader.
[1.0.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.0
[1.0.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.2
[1.0.3]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.3
[1.0.4]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.4
[1.0.5]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.5
[1.0.6]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.6
[1.0.7]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.7
[1.0.8]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.0.8
[1.1.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v1.1.0
[2.0.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.0.0
[2.1.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.1.0
[2.2.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.2.0
[2.3.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.3.0
[2.4.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.4.0
[2.4.1]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.4.1
[2.4.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.4.2
[2.5.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.5.0
[2.6.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.6.0
[2.6.1]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.6.1
[2.6.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.6.2
[2.6.3]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.6.3
[2.7.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.0
[2.7.1]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.1
[2.7.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.2
[2.7.3]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.3
[2.7.4]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.4
[2.7.5]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.5
[2.7.6]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.7.6
[2.8.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.8.0
[2.9.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.9.0
[2.9.1]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.9.1
[2.9.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.9.2
[2.9.3]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.9.3
[2.9.4]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.9.4
[2.10.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.10.0
[2.11.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.11.0
[2.11.1]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.11.1
[2.11.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.11.2
[2.11.3]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.11.3
[2.11.4]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.11.4
[2.11.5]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.11.5
[2.12.0]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.12.0
[2.12.1]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.12.1
[2.12.2]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.12.2
[2.12.3]: https://github.com/calmcacil/sonarr-anime-bridge/releases/tag/v2.12.3
