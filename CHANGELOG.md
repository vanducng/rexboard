# Changelog

## [0.39.0](https://github.com/vanducng/rexboard/compare/v0.38.0...v0.39.0) (2026-12-26)


### Features

* **jump:** jump to panes on a host reached without Tailscale ([#211](https://github.com/vanducng/rexboard/issues/211)) ([6839fae](https://github.com/vanducng/rexboard/commit/6839fae12ca3c2d6221930f545f496ce7e1740a2))
* **serve:** date the lines in serve.log and say when a serve crashed ([#206](https://github.com/vanducng/rexboard/issues/206)) ([d9f14ab](https://github.com/vanducng/rexboard/commit/d9f14abd8198489b2845b8694e0f96ceb7fe82f8))


### Bug Fixes

* **serve:** keep the log and history within limits while serve runs ([#210](https://github.com/vanducng/rexboard/issues/210)) ([064a1e1](https://github.com/vanducng/rexboard/commit/064a1e160ff41737266107060807b91fbc80452d))
* **serve:** keep the usage file of every live tmux pane ([#207](https://github.com/vanducng/rexboard/issues/207)) ([2e8e276](https://github.com/vanducng/rexboard/commit/2e8e276553b625b2270e4a038efee1127de0f50d))

## [0.38.0](https://github.com/vanducng/rexboard/compare/v0.37.2...v0.38.0) (2026-12-25)


### Features

* **board:** come back by itself after serve dies ([#201](https://github.com/vanducng/rexboard/issues/201)) ([d9ea002](https://github.com/vanducng/rexboard/commit/d9ea00245248fe07c469d79f10ac7a2195a21dd8))


### Bug Fixes

* **board:** show a new result as unseen when it arrives out of sight ([#198](https://github.com/vanducng/rexboard/issues/198)) ([bb6be92](https://github.com/vanducng/rexboard/commit/bb6be92d3e9f8bb9a75a3477fe6b8705df6ea6b6))
* **hook:** report from Linux panes whose hooks have no terminal ([#199](https://github.com/vanducng/rexboard/issues/199)) ([b424e38](https://github.com/vanducng/rexboard/commit/b424e38a3bb2870f6eb1b8e733256f5ff7376adb))
* **serve:** show each pane once when one server has several names ([#200](https://github.com/vanducng/rexboard/issues/200)) ([6772c81](https://github.com/vanducng/rexboard/commit/6772c81ba47049cec60ae0585c512ad04b9a7942))
* **state:** create the state folder and its files with the documented modes ([#197](https://github.com/vanducng/rexboard/issues/197)) ([890b570](https://github.com/vanducng/rexboard/commit/890b570d2ebb27f2a1d52c831e4c7508c61f5adf))


### Performance Improvements

* **hook:** start tmux once for the pane's terminal and options ([#203](https://github.com/vanducng/rexboard/issues/203)) ([d1de90e](https://github.com/vanducng/rexboard/commit/d1de90e3b915e41dc9f928f97f5ad0a19d61770f))
* **serve:** stop rebuilding every row for each spinner frame ([#204](https://github.com/vanducng/rexboard/issues/204)) ([9e959ab](https://github.com/vanducng/rexboard/commit/9e959ab1afa04daa97ebff2c9a7c7c567b94c706))

## [0.37.2](https://github.com/vanducng/rexboard/compare/v0.37.1...v0.37.2) (2026-12-25)


### Bug Fixes

* **serve:** answer board questions after the first snapshot, not before ([#195](https://github.com/vanducng/rexboard/issues/195)) ([9911949](https://github.com/vanducng/rexboard/commit/991194922ed5c6fc11b1183ea79e7c380269d1cf))

## [0.37.1](https://github.com/vanducng/rexboard/compare/v0.37.0...v0.37.1) (2026-12-17)


### Bug Fixes

* **board:** only-kept follows the current view ([#189](https://github.com/vanducng/rexboard/issues/189)) ([3ed6695](https://github.com/vanducng/rexboard/commit/3ed669503afe776f0585db1816fb31c5146c67d7))
* **observer:** drop a pane once it leaves the session's blocks ([#191](https://github.com/vanducng/rexboard/issues/191)) ([fa9d28a](https://github.com/vanducng/rexboard/commit/fa9d28acd7fb8e980b733fb60e048cf75bc6fb2b))

## [0.37.0](https://github.com/vanducng/rexboard/compare/v0.36.1...v0.37.0) (2026-12-06)


### Features

* **rex:** submit a line as one input and read only the screen on Rex Server 1.0.2 ([#186](https://github.com/vanducng/rexboard/issues/186)) ([4db026f](https://github.com/vanducng/rexboard/commit/4db026fd7b8524639ac9390c23845392fc6b183e))


### Bug Fixes

* **board:** show a renamed pane and give working no-app jump advice ([#188](https://github.com/vanducng/rexboard/issues/188)) ([0ffc45a](https://github.com/vanducng/rexboard/commit/0ffc45abc5a542262aab35af20fdfb58edbf6725))

## [0.36.1](https://github.com/vanducng/rexboard/compare/v0.36.0...v0.36.1) (2026-12-06)


### Bug Fixes

* **jump:** ask each connection of the Rex app until one has the window ([#184](https://github.com/vanducng/rexboard/issues/184)) ([47e2d48](https://github.com/vanducng/rexboard/commit/47e2d48820d2ad7f7b47bdacb373078b98ec5dc8))

## [0.36.0](https://github.com/vanducng/rexboard/compare/v0.35.0...v0.36.0) (2026-11-23)


### Features

* **marks:** give a pane a letter and jump to it with jump [@a](https://github.com/a) ([#182](https://github.com/vanducng/rexboard/issues/182)) ([2b48bd9](https://github.com/vanducng/rexboard/commit/2b48bd9810b65fcfa723ad05f324749bb45dc288))

## [0.35.0](https://github.com/vanducng/rexboard/compare/v0.34.5...v0.35.0) (2026-11-23)


### Features

* **jump:** jump to the row the board shows with --shown ([#180](https://github.com/vanducng/rexboard/issues/180)) ([c641548](https://github.com/vanducng/rexboard/commit/c641548e49ad0be843e608ff19e1f737ad553c6a))

## [0.34.5](https://github.com/vanducng/rexboard/compare/v0.34.4...v0.34.5) (2026-11-23)


### Bug Fixes

* **hooks:** keep a pi subagent's child run from reporting into its parent's pane ([#178](https://github.com/vanducng/rexboard/issues/178)) ([097f912](https://github.com/vanducng/rexboard/commit/097f912d492ee22e90a85c9d35680389bf6f0f12))

## [0.34.4](https://github.com/vanducng/rexboard/compare/v0.34.3...v0.34.4) (2026-11-22)


### Bug Fixes

* **jump:** wait for a slow Rex app and say what is known ([#176](https://github.com/vanducng/rexboard/issues/176)) ([0fe70a4](https://github.com/vanducng/rexboard/commit/0fe70a45ce2bf5bf8597fe16b22433ab12aad52e))

## [0.34.3](https://github.com/vanducng/rexboard/compare/v0.34.2...v0.34.3) (2026-11-22)


### Bug Fixes

* **tui:** keep the group name on top when the list scrolls ([#173](https://github.com/vanducng/rexboard/issues/173)) ([6fc986c](https://github.com/vanducng/rexboard/commit/6fc986c7725619861e55448ff08c1684d8d791de))

## [0.34.2](https://github.com/vanducng/rexboard/compare/v0.34.1...v0.34.2) (2026-11-22)


### Miscellaneous Chores

* release 0.34.2 ([#171](https://github.com/vanducng/rexboard/issues/171)) ([bb4ef09](https://github.com/vanducng/rexboard/commit/bb4ef0940c56943c5e4e3cd717c245a9aba4ff43))

## [0.34.1](https://github.com/vanducng/rexboard/compare/v0.34.0...v0.34.1) (2026-11-21)


### Bug Fixes

* **cli:** take --keep group names as rexboard prints them ([#167](https://github.com/vanducng/rexboard/issues/167)) ([c0ee313](https://github.com/vanducng/rexboard/commit/c0ee3134d4e8200f3cf0bf107cbd2cdc4928a04e))

## [0.34.0](https://github.com/vanducng/rexboard/compare/v0.33.0...v0.34.0) (2026-11-21)


### Features

* **tui:** keep and show only the groups you work in ([#165](https://github.com/vanducng/rexboard/issues/165)) ([90ee3d0](https://github.com/vanducng/rexboard/commit/90ee3d0a997ac41cafbcd88e2bdbb85e04894f94))

## [0.33.0](https://github.com/vanducng/rexboard/compare/v0.32.0...v0.33.0) (2026-11-11)


### Features

* **hook:** report configured decision signals ([#163](https://github.com/vanducng/rexboard/issues/163)) ([e38ca66](https://github.com/vanducng/rexboard/commit/e38ca66b962827b02197dac6861bccda4d9d3f65))

## [0.32.0](https://github.com/vanducng/rexboard/compare/v0.31.0...v0.32.0) (2026-11-11)


### Features

* **tui:** open the board and the popup where the last run left them ([#160](https://github.com/vanducng/rexboard/issues/160)) ([ba88d80](https://github.com/vanducng/rexboard/commit/ba88d808c5e17f002e42d81462e48628b315e684))


### Bug Fixes

* **tui:** say what clears the text and the status in the footer of each mode ([#162](https://github.com/vanducng/rexboard/issues/162)) ([9a16810](https://github.com/vanducng/rexboard/commit/9a1681029424f92ebb740de72eb3ab4d9900b452))

## [0.31.0](https://github.com/vanducng/rexboard/compare/v0.30.0...v0.31.0) (2026-11-11)


### Features

* **cli:** run the whole board as a popup with board --once ([#158](https://github.com/vanducng/rexboard/issues/158)) ([a4f8d44](https://github.com/vanducng/rexboard/commit/a4f8d44a8be2e8f87afff60de7229df258a20301))

## [0.30.0](https://github.com/vanducng/rexboard/compare/v0.29.0...v0.30.0) (2026-11-11)


### Features

* **cli:** show only the marked rows with f*, and open board and pick narrowed ([#156](https://github.com/vanducng/rexboard/issues/156)) ([a5ae2fd](https://github.com/vanducng/rexboard/commit/a5ae2fd818cdef4f68401e2c250fcf7025e89a2f))

## [0.29.0](https://github.com/vanducng/rexboard/compare/v0.28.0...v0.29.0) (2026-11-10)


### Features

* **cli:** filter rows by the source that marked them ([#154](https://github.com/vanducng/rexboard/issues/154)) ([d108d77](https://github.com/vanducng/rexboard/commit/d108d7744f5e328616a598638cee74094c46cd7a))

## [0.28.0](https://github.com/vanducng/rexboard/compare/v0.27.1...v0.28.0) (2026-11-10)


### Features

* **cli:** ls --view says each row's group, in a column and as view_group ([#153](https://github.com/vanducng/rexboard/issues/153)) ([076228d](https://github.com/vanducng/rexboard/commit/076228d9917cf84cbee114f06ee3ca23598583ec))
* **tui:** * favorites a pane, as a third source of marks ([#150](https://github.com/vanducng/rexboard/issues/150)) ([946dd67](https://github.com/vanducng/rexboard/commit/946dd677e30a9af789dd56f5b2eeb9fcf52a0e98))

## [0.27.1](https://github.com/vanducng/rexboard/compare/v0.27.0...v0.27.1) (2026-11-10)


### Bug Fixes

* **serve:** a bad config.toml keeps the remote hosts and says so ([#149](https://github.com/vanducng/rexboard/issues/149)) ([f9ed40b](https://github.com/vanducng/rexboard/commit/f9ed40bbfc5d3ae066948e6456330beca1f32c98))

## [0.27.0](https://github.com/vanducng/rexboard/compare/v0.26.0...v0.27.0) (2026-11-10)


### Features

* **ext:** extensions can mark rows, and the card says why a row is marked ([#147](https://github.com/vanducng/rexboard/issues/147)) ([237998f](https://github.com/vanducng/rexboard/commit/237998ff63529cda316c8913174358eeff90a3ea))

## [0.26.0](https://github.com/vanducng/rexboard/compare/v0.25.0...v0.26.0) (2026-11-10)


### Features

* **tui:** ' jumps to marked rows, and next --marked does it from a script ([#146](https://github.com/vanducng/rexboard/issues/146)) ([d09e66d](https://github.com/vanducng/rexboard/commit/d09e66d2f8d171041fed0162c8381e224b37d762))
* **tui:** mark rows by config rules, shown as a star before the number ([#144](https://github.com/vanducng/rexboard/issues/144)) ([cb7f1ab](https://github.com/vanducng/rexboard/commit/cb7f1ab1603857956e374870b8245faa2f658b41))

## [0.25.0](https://github.com/vanducng/rexboard/compare/v0.24.0...v0.25.0) (2026-11-10)


### Features

* **tui:** add a built-in session view ([#141](https://github.com/vanducng/rexboard/issues/141)) ([7a372de](https://github.com/vanducng/rexboard/commit/7a372de84a25c630e784e1a70cc63e612ff6faec))
* **tui:** tui.json digits jump to a row, g and digits swap ([#143](https://github.com/vanducng/rexboard/issues/143)) ([a7cdedf](https://github.com/vanducng/rexboard/commit/a7cdedf08351d0d903a6a18daa04ec1d96472f5c))

## [0.24.0](https://github.com/vanducng/rexboard/compare/v0.23.0...v0.24.0) (2026-11-01)


### Features

* **tui:** persist picker view and sort ([#139](https://github.com/vanducng/rexboard/issues/139)) ([2162f48](https://github.com/vanducng/rexboard/commit/2162f4838bc22fae2356029380a19f21de9cd62e))

## [0.23.0](https://github.com/vanducng/rexboard/compare/v0.22.0...v0.23.0) (2026-11-01)


### Features

* **tui:** cap MSG's share so PROJECT and RIG fit whole on a wide board ([#135](https://github.com/vanducng/rexboard/issues/135)) ([1b18614](https://github.com/vanducng/rexboard/commit/1b1861424eda91e0f087598088dd1dc19ed75020))

## [0.22.0](https://github.com/vanducng/rexboard/compare/v0.21.0...v0.22.0) (2026-11-01)


### Features

* **tui:** extension and opt-in usage columns hide while no row has a value ([#134](https://github.com/vanducng/rexboard/issues/134)) ([24426d6](https://github.com/vanducng/rexboard/commit/24426d631c211dcf8c958314a92cbcc19db78ddd))
* **tui:** the p preview strip is removed, and c shows the card ([#132](https://github.com/vanducng/rexboard/issues/132)) ([04a4325](https://github.com/vanducng/rexboard/commit/04a4325faa270bfef4b4b4fa7b70bdf22fab758f))
* **usage:** an EFFORT column after MODEL, and [models] aliases so one model reads one way ([#129](https://github.com/vanducng/rexboard/issues/129)) ([1b9de9f](https://github.com/vanducng/rexboard/commit/1b9de9f5e4ec7f979550ec8eaa4ef6053d084bb0))

## [0.21.0](https://github.com/vanducng/rexboard/compare/v0.20.0...v0.21.0) (2026-11-01)


### Features

* **tui:** extension columns fit their values, and a manifest or tui.json can set a field's width ([#128](https://github.com/vanducng/rexboard/issues/128)) ([eb82766](https://github.com/vanducng/rexboard/commit/eb82766f50ee4cdcc19630706527471d627b7183))

## [0.20.0](https://github.com/vanducng/rexboard/compare/v0.19.0...v0.20.0) (2026-10-31)


### Features

* **tui:** MODEL and CTX follow HARNESS, with TOK, COST and 5H after CTX ([#121](https://github.com/vanducng/rexboard/issues/121)) ([3b39618](https://github.com/vanducng/rexboard/commit/3b396180f5265bf2890abb6c84cd157ddd169e0c))


### Bug Fixes

* **hooks:** status, install and uninstall know rexboard's hooks by any path and in a portable form ([#120](https://github.com/vanducng/rexboard/issues/120)) ([d21644b](https://github.com/vanducng/rexboard/commit/d21644b8eae1d4ca4cff7cd923ace56bac3a80ae))

## [0.19.0](https://github.com/vanducng/rexboard/compare/v0.18.0...v0.19.0) (2026-10-31)


### Features

* **tui:** list first, p shows a live preview strip, c the card, and tail_lines sets the tail ([#119](https://github.com/vanducng/rexboard/issues/119)) ([5f1d0f6](https://github.com/vanducng/rexboard/commit/5f1d0f627cdf87fc42b032304d52449c5e915091))
* **tui:** number the rows on screen, and 1-99 selects by number ([#117](https://github.com/vanducng/rexboard/issues/117)) ([d31edeb](https://github.com/vanducng/rexboard/commit/d31edeb08646ffae997b474e6c921ee93b1d6284))

## [0.18.0](https://github.com/vanducng/rexboard/compare/v0.17.0...v0.18.0) (2026-10-31)


### Features

* **usage:** usage reaches every host through a usage record in the status Rex keeps ([#116](https://github.com/vanducng/rexboard/issues/116)) ([2561e21](https://github.com/vanducng/rexboard/commit/2561e212a509f94cbf3a4c25b2f3e0b6bcc3c97c))


### Bug Fixes

* **ext:** the adapter's stderr is given out before a run returns ([#112](https://github.com/vanducng/rexboard/issues/112)) ([f229920](https://github.com/vanducng/rexboard/commit/f22992090dffd718178f2e307645560274d010b3))

## [0.17.0](https://github.com/vanducng/rexboard/compare/v0.16.3...v0.17.0) (2026-10-31)


### Features

* **ext:** extensions can declare actions, and ext run starts one ([#104](https://github.com/vanducng/rexboard/issues/104)) ([cac5914](https://github.com/vanducng/rexboard/commit/cac59145b865173fec7746bdb0e821e810ac8ac1))
* **tui:** send a message from the board with x, an input line and a confirm ([#106](https://github.com/vanducng/rexboard/issues/106)) ([99978fe](https://github.com/vanducng/rexboard/commit/99978fe62dcd1d4a6f4adfa5cb31314c238e36a5))
* **tui:** the card's facts are a grid, and hooks status says how to try Nerd Font icons ([#102](https://github.com/vanducng/rexboard/issues/102)) ([e9ce509](https://github.com/vanducng/rexboard/commit/e9ce5090c94ce6a5b6a33e17bba4b77fa3596cb6))

## [0.16.3](https://github.com/vanducng/rexboard/compare/v0.16.2...v0.16.3) (2026-10-30)


### Bug Fixes

* **tui:** host shows whole names, msg keeps a floor, column widths in tui.json ([#100](https://github.com/vanducng/rexboard/issues/100)) ([b011e10](https://github.com/vanducng/rexboard/commit/b011e10f2058c69c76a6a5eab8596f11bf34639c))

## [0.16.2](https://github.com/vanducng/rexboard/compare/v0.16.1...v0.16.2) (2026-10-30)


### Bug Fixes

* **serve:** follow a block that moves between windows and drop one that is detached ([#98](https://github.com/vanducng/rexboard/issues/98)) ([9598a2a](https://github.com/vanducng/rexboard/commit/9598a2aa13e257494199695185d4ecfc0e34634c))
* **tui:** card follows a short list, columns fit their labels, only a short lead is bold ([#99](https://github.com/vanducng/rexboard/issues/99)) ([d358440](https://github.com/vanducng/rexboard/commit/d358440e5f7076c313434862de9a1dee16f75ae3))
* **tui:** treat the sh wrapper around tmux as tmux for status and close ([#96](https://github.com/vanducng/rexboard/issues/96)) ([b7bb62f](https://github.com/vanducng/rexboard/commit/b7bb62f33016fc7e98798707a7e286a3b6140130))

## [0.16.1](https://github.com/vanducng/rexboard/compare/v0.16.0...v0.16.1) (2026-10-30)


### Bug Fixes

* **serve:** announce blocks that Rex places after creating them ([c63a671](https://github.com/vanducng/rexboard/commit/c63a67128bfbf1672de8e7524003ed39d2716c92))
* **serve:** find a pane's tmux client under its wrapper ([f67cca5](https://github.com/vanducng/rexboard/commit/f67cca53edcd730fa160a6334639efb8f88a440c))

## [0.16.0](https://github.com/vanducng/rexboard/compare/v0.15.0...v0.16.0) (2026-10-27)


### Features

* **hooks:** uninstall, and status on a linked file ([#90](https://github.com/vanducng/rexboard/issues/90)) ([cf27fa3](https://github.com/vanducng/rexboard/commit/cf27fa37d17c96a90bd5a91a38c95fbfe15cfbc8))
* **tui:** card keeps paragraphs and lays out lists, quotes, code and tables ([#92](https://github.com/vanducng/rexboard/issues/92)) ([0ba8066](https://github.com/vanducng/rexboard/commit/0ba806696959760c9ff17009f9c1ecab71978b11))

## [0.15.0](https://github.com/vanducng/rexboard/compare/v0.14.1...v0.15.0) (2026-10-27)


### Features

* **tui:** part grouped views by fit, drop the grouped column, harness marks from the adapter ([#86](https://github.com/vanducng/rexboard/issues/86)) ([dc5cde2](https://github.com/vanducng/rexboard/commit/dc5cde2f7b24644c73615aafe5de7f11f8bf2d5b))
* **tui:** render inline markdown in MSG and the card ([#89](https://github.com/vanducng/rexboard/issues/89)) ([f39e818](https://github.com/vanducng/rexboard/commit/f39e818e281c63a7fe6047f1134e5ab6a0c11002))


### Bug Fixes

* **hooks:** refuse linked config files and directories ([#87](https://github.com/vanducng/rexboard/issues/87)) ([b321c1d](https://github.com/vanducng/rexboard/commit/b321c1d2d1ffe3d9476a08f5b77e59f5ae2cb531))

## [0.14.1](https://github.com/vanducng/rexboard/compare/v0.14.0...v0.14.1) (2026-10-27)


### Bug Fixes

* **hooks:** hooks and the status line fail open, by full path ([95ce655](https://github.com/vanducng/rexboard/commit/95ce6553af212b713820e969638407ceb21cf28d))

## [0.14.0](https://github.com/vanducng/rexboard/compare/v0.13.0...v0.14.0) (2026-10-27)


### Features

* **hooks:** rexboard hook and hooks install, status and replay, for Claude Code, Codex and pi ([3817e60](https://github.com/vanducng/rexboard/commit/3817e60ef9f5a0c33904e88b00207db9cf64f201))

## [0.13.0](https://github.com/vanducng/rexboard/compare/v0.12.0...v0.13.0) (2026-10-27)


### Features

* **harness:** model and context per agent, from each harness's own turn ([7f15ba5](https://github.com/vanducng/rexboard/commit/7f15ba54aaf459f356116d19d17dc2a53d162cc7))

## [0.12.0](https://github.com/vanducng/rexboard/compare/v0.11.1...v0.12.0) (2026-10-26)


### Features

* **cli:** answer and close a pane, pinned to the dialog the caller read ([c43955b](https://github.com/vanducng/rexboard/commit/c43955b6b1d0a8ba8c3eeb8460d42906fc985f7c))

## [0.11.1](https://github.com/vanducng/rexboard/compare/v0.11.0...v0.11.1) (2026-10-26)


### Bug Fixes

* **tui:** one card height, its text scrolling, a blank row above the footer ([293e3af](https://github.com/vanducng/rexboard/commit/293e3af4f4b3002ea02ee57e0a58c5175127db02))

## [0.11.0](https://github.com/vanducng/rexboard/compare/v0.10.0...v0.11.0) (2026-10-26)


### Features

* **cli:** show, views, hosts, and ls view, filter, status and sort, as on the board ([5c2658a](https://github.com/vanducng/rexboard/commit/5c2658a9f0d1d27a0f25afeed05a9f9365589060))

## [0.10.0](https://github.com/vanducng/rexboard/compare/v0.9.0...v0.10.0) (2026-10-26)


### Features

* **tui:** a short card bar with a facts block, the key table on the footer, optional Nerd Font icons ([914fa4a](https://github.com/vanducng/rexboard/commit/914fa4a0cfac92d3975b786a024301f7cbc7588d))

## [0.9.0](https://github.com/vanducng/rexboard/compare/v0.8.0...v0.9.0) (2026-10-26)


### Features

* **tui:** back to the last pane, close with confirmation, copy a message or place ([#59](https://github.com/vanducng/rexboard/issues/59)) ([6f03476](https://github.com/vanducng/rexboard/commit/6f03476171aa670d69cb3bfc55ccf6f6e3ca59b1))
* **tui:** vim-friendly keymap from one key table ([05cd17e](https://github.com/vanducng/rexboard/commit/05cd17e960e8cc2264f8f36a415b2e0e99a0c624))

## [0.8.0](https://github.com/vanducng/rexboard/compare/v0.7.0...v0.8.0) (2026-10-26)


### Features

* **tui:** a moving spinner for working and one shape per state ([#58](https://github.com/vanducng/rexboard/issues/58)) ([3b59692](https://github.com/vanducng/rexboard/commit/3b59692018d9b03d7b01428d752cb1837f3a00e3))
* **tui:** extension fields as views, columns and filter keys ([#54](https://github.com/vanducng/rexboard/issues/54)) ([68038c6](https://github.com/vanducng/rexboard/commit/68038c6ca36b070bb80e162573650d5f7a35e9c7))
* **tui:** the full view shows the pane's colours ([#53](https://github.com/vanducng/rexboard/issues/53)) ([301c427](https://github.com/vanducng/rexboard/commit/301c4277723da09a05ead4490bd8a5745fe4b103))


### Bug Fixes

* **tui:** the cut mark keeps a coloured row's band ([#55](https://github.com/vanducng/rexboard/issues/55)) ([59c5f8e](https://github.com/vanducng/rexboard/commit/59c5f8ec1361aa42222183924d30e13a34c07727))

## [0.7.0](https://github.com/vanducng/rexboard/compare/v0.6.2...v0.7.0) (2026-10-26)


### Features

* **cli:** rexboard ext ls, test and new, with an example extension ([#52](https://github.com/vanducng/rexboard/issues/52)) ([4031238](https://github.com/vanducng/rexboard/commit/40312384d74f048fd398895b3aec63dd7164bc54))
* **serve:** run tool extensions over a versioned contract ([#46](https://github.com/vanducng/rexboard/issues/46)) ([f241b20](https://github.com/vanducng/rexboard/commit/f241b2009f6280e4e40a7a119cacca80ddf95c70))
* **tui:** space opens a live full-screen view of the pane ([#50](https://github.com/vanducng/rexboard/issues/50)) ([2956df0](https://github.com/vanducng/rexboard/commit/2956df0a5b0c422846668a5cfda9bcf0243732d7))


### Bug Fixes

* **cli:** rexboard upgrade refreshes the brew tap first ([#51](https://github.com/vanducng/rexboard/issues/51)) ([81f68c5](https://github.com/vanducng/rexboard/commit/81f68c5b74982cb9ac04e476fda4ca567c241b1b))

## [0.6.2](https://github.com/vanducng/rexboard/compare/v0.6.1...v0.6.2) (2026-10-26)


### Bug Fixes

* **tui:** answer a tmux seat whose dialog reports twice, and match the whole dialog ([#47](https://github.com/vanducng/rexboard/issues/47)) ([89589cc](https://github.com/vanducng/rexboard/commit/89589cc12729e8793f1c12cf7600f5564319d1eb))

## [0.6.1](https://github.com/vanducng/rexboard/compare/v0.6.0...v0.6.1) (2026-10-26)


### Bug Fixes

* **tui:** drop the pane tail after an answer ([#44](https://github.com/vanducng/rexboard/issues/44)) ([920a5ef](https://github.com/vanducng/rexboard/commit/920a5ef83934a82997833c05bcfb8826b741e76c))

## [0.6.0](https://github.com/vanducng/rexboard/compare/v0.5.0...v0.6.0) (2026-10-26)


### Features

* **tui:** a turn card at the bottom shows how each agent's turn ended ([#40](https://github.com/vanducng/rexboard/issues/40)) ([7987416](https://github.com/vanducng/rexboard/commit/79874167e0da074914814774b6c3a0e8daa2c42b))
* **tui:** answer an agent from the board with a guarded answer mode ([#42](https://github.com/vanducng/rexboard/issues/42)) ([d9e72ed](https://github.com/vanducng/rexboard/commit/d9e72eda00ce1b1cff28bffce29683bc5d155c1e))

## [0.5.0](https://github.com/vanducng/rexboard/compare/v0.4.0...v0.5.0) (2026-10-26)


### Features

* **tui:** peek reads only the end of a pane, within 3 seconds ([#37](https://github.com/vanducng/rexboard/issues/37)) ([fdd7fc1](https://github.com/vanducng/rexboard/commit/fdd7fc1076ff7f3af629e551cee129b0ab254194))

## [0.4.0](https://github.com/vanducng/rexboard/compare/v0.3.0...v0.4.0) (2026-10-26)


### Features

* **cli:** rexboard upgrade upgrades the way rexboard was installed ([#36](https://github.com/vanducng/rexboard/issues/36)) ([e7bec12](https://github.com/vanducng/rexboard/commit/e7bec1204f7d9ae29ee8c8f4a427ee39dfbc1b62))
* **tui:** c hides and shows the detail pane ([#33](https://github.com/vanducng/rexboard/issues/33)) ([e81e033](https://github.com/vanducng/rexboard/commit/e81e0330fdbdf5763cde5357cb470e95a29da76f))


### Bug Fixes

* **serve:** restart an older or silent serve after an upgrade ([#31](https://github.com/vanducng/rexboard/issues/31)) ([37557f4](https://github.com/vanducng/rexboard/commit/37557f408080503cabcda5452b247511dd419b3b))
* **tui:** show c pane at 80 columns while the pane is hidden ([#35](https://github.com/vanducng/rexboard/issues/35)) ([f6aed9c](https://github.com/vanducng/rexboard/commit/f6aed9cbdcb3bb9604b0db1293cfeef92ba1ef37))

## [0.3.0](https://github.com/vanducng/rexboard/compare/v0.2.0...v0.3.0) (2026-10-26)


### ⚠ BREAKING CHANGES

* **window:** `rexboard window` and `jump.pre_cmd` are removed, along with the `JUMP` error code that only pre_cmd raised. Run `rexboard` in the Rex tab you want the board in; a jump opens the agent's session in that same window. An old `[jump]` table is ignored.

### Features

* **tui:** a table view sorted by any column, by key or header click ([495b3c5](https://github.com/vanducng/rexboard/commit/495b3c564cfa516fb4f9cc0e79ade09162525f28))
* **tui:** fill the detail pane with the peek's newest lines, wrapped from the bottom ([#24](https://github.com/vanducng/rexboard/issues/24)) ([a3b24f7](https://github.com/vanducng/rexboard/commit/a3b24f7fbbc34e57caba3cc7fb77a56beb50aa19))
* **tui:** filter the board to one status with f and a letter ([#20](https://github.com/vanducng/rexboard/issues/20)) ([e50bdc1](https://github.com/vanducng/rexboard/commit/e50bdc1d2ad87e4fa40c2ac5e0bc179f9bad8b28))
* **tui:** put a blank row between the board's title and its column header ([#17](https://github.com/vanducng/rexboard/issues/17)) ([2457d0b](https://github.com/vanducng/rexboard/commit/2457d0b17ff74f0714b5dc3571934c317f12f2db))
* **tui:** split WHERE into SESSION, WINDOW and BLOCK on a wide list ([#26](https://github.com/vanducng/rexboard/issues/26)) ([5fc01a1](https://github.com/vanducng/rexboard/commit/5fc01a12bbd8a036db02dd8eb52c51fb75ca201f))
* **tui:** widen the detail pane to a third and let &lt; and &gt; resize it ([#21](https://github.com/vanducng/rexboard/issues/21)) ([2b09a32](https://github.com/vanducng/rexboard/commit/2b09a32cdc98bc1f2025e98e992a62a2837a432c))


### Bug Fixes

* **serve:** put the socket beside serve.lock so every caller finds the one serve ([#19](https://github.com/vanducng/rexboard/issues/19)) ([bc82864](https://github.com/vanducng/rexboard/commit/bc828644afe3e1ebeea0f2d0d0ce961441b1224c))
* **tui:** stop table-view redraws on mouse motion, keep a clicked row in place, and stop the wheel at the ends ([#29](https://github.com/vanducng/rexboard/issues/29)) ([4769a60](https://github.com/vanducng/rexboard/commit/4769a6018e73fb06b69878ecdfd35cd52ec39cea))


### Code Refactoring

* **window:** remove the window command, jump.pre_cmd and the board's terminal title ([#25](https://github.com/vanducng/rexboard/issues/25)) ([d1e76cc](https://github.com/vanducng/rexboard/commit/d1e76ccd420f5dcb4754f61dac5a37d6f3638a5a))

## [0.2.0](https://github.com/vanducng/rexboard/compare/v0.1.0...v0.2.0) (2026-10-25)


### Features

* **tui:** name the board's columns in a header row ([fb944ec](https://github.com/vanducng/rexboard/commit/fb944ec36aef40d19494618b9c84f1679a368619))
* **tui:** views by status, flat, harness and host, with k9s-style sort ([82f8112](https://github.com/vanducng/rexboard/commit/82f811237ef3c9ae9d972f0699ec7ffd88bebb42))
* **window:** show the board in the Rex window you are in ([9049b16](https://github.com/vanducng/rexboard/commit/9049b165ebe92ad080c63ad97a1de56b8a050461))


### Bug Fixes

* **event:** keep a host alive when Rex sends an observer line rexboard cannot read ([#15](https://github.com/vanducng/rexboard/issues/15)) ([9a23779](https://github.com/vanducng/rexboard/commit/9a23779ed3578193b64b2f5fa56812d5fd81dcea))

## 0.1.0 (2026-10-25)


### Features

* **board:** derive attention rows with since, turn, seen and groups ([#5](https://github.com/vanducng/rexboard/issues/5)) ([56aa7fc](https://github.com/vanducng/rexboard/commit/56aa7fc5244d56503f168326016ebbbbd8b49546))
* **jump:** jump, next and pick land on the pane in the main Rex window ([#8](https://github.com/vanducng/rexboard/issues/8)) ([35deff4](https://github.com/vanducng/rexboard/commit/35deff491a415ea3e68799abf1c16a6e328fad7c))
* **ls:** list agent panes across Rex hosts from one Lua snapshot ([#2](https://github.com/vanducng/rexboard/issues/2)) ([b6859f0](https://github.com/vanducng/rexboard/commit/b6859f0a38bbe92ddea5043bbb84e6b1d688d09f))
* **serve:** share board state through a daemon with persisted since and seen ([#6](https://github.com/vanducng/rexboard/issues/6)) ([1d910e4](https://github.com/vanducng/rexboard/commit/1d910e4316b1ec6f0c1bbce22bb6abb09e487343))
* **tui:** board TUI with grouped attention rows, detail and peek ([#7](https://github.com/vanducng/rexboard/issues/7)) ([d8c173e](https://github.com/vanducng/rexboard/commit/d8c173e0d3f70b6543d812e344c3a5adad26c675))
* **watch:** stream host events from one Lua observer per host ([#3](https://github.com/vanducng/rexboard/issues/3)) ([91f5d24](https://github.com/vanducng/rexboard/commit/91f5d247ba223969c72f7080782406a07a2a1e02))
* **window:** show the board in its own Rex app window, with the README demo ([#9](https://github.com/vanducng/rexboard/issues/9)) ([7348ce3](https://github.com/vanducng/rexboard/commit/7348ce3ee8b94eddcdc87f03011549d0285997c5))


### Bug Fixes

* **rex:** keep caller targets out of rex calls, attach before destroy ([#10](https://github.com/vanducng/rexboard/issues/10)) ([55e2a22](https://github.com/vanducng/rexboard/commit/55e2a222934a63211aaade6044a4f2f61a16de41))
