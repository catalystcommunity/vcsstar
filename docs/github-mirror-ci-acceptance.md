# GitHub mirror CI acceptance

The test ran on 2026-11-30 UTC. Squizzlezig sent signed HTTPS events for `xtestingx/mirror` to the isolated Reactorcide project `01a228a5-b0c0-fcfb-7c2f-9245bfd80aa8`. The two-way GitHub mirror stayed active. The GitHub repository had zero direct CI webhooks.

## PR opened on Vcsstar

Vcsstar PR [25](https://vcsstar.squizzlezig.com/xtestingx/mirror/pulls/25) and GitHub PR [26](https://github.com/xtestingx-catalyst/xtestingx-mirror/pull/26).

Initial head `ac1cf7cc9ce157f1e339b42eb3e2dc5b8d7fd1cb`. Updated head `f2da0a9efb140e15da500fea24dfa55be2f123e3`. Initial base `89344dd0eb3933efeb42f9d40893abaf0451401b`. Merge commit `b2473ccf480947f347471f1477a3964e621615e8`.

| Vcsstar event | Actor | Revision | Journal sequence | Signed delivery ID | Reactorcide event or approval ID |
| --- | --- | --- | ---: | --- | --- |
| `pr_opened` | reviewer | `ac1cf7cc9ce1` | 400 | `01a229e8-0580-73bb-8e8c-c081f3cacfe1` | `01a229e8-0c63-a5fe-d789-4229fd5d48a2` |
| `pr_comment` native-native<br>Local `01a229ec-0230-7098-b44a-9d0cc2210608`<br>GitHub `comment:26:7265609628` | reviewer | `ac1cf7cc9ce1` | 416 | `01a229ec-0330-7690-9f85-74740fa59e8d` | `01a229ec-0a50-62af-4846-e6757460a6e7` |
| `pr_comment` native-github<br>Local `e36f5764-4020-5d43-8e36-a6783393021c`<br>GitHub `comment:26:7265583186` | TodPunk | `ac1cf7cc9ce1` | 431 | `01a229ed-d798-73ab-8409-53f89f38fc09` | `01a229ed-dd80-ed4a-efdb-e652b3f47f0e` |
| `pr_head_moved` | TodPunk | `f2da0a9efb14` | 436 | `01a229ee-af86-7053-b989-dcce14e8acff` | `01a229ee-b82e-5c62-b453-25d9ce90c979` |
| `pr_review`<br>Local `626bf829-9652-5d08-a4fb-e1fade3a9e71`<br>GitHub `review:26:6105751367` | TodPunk | `f2da0a9efb14` | 468 | `01a229f3-b75e-7555-a409-2be540ee58c2` | `01a229f3-bf80-fa61-110b-41b6dac9da58` |
| `pr_closed` | TodPunk | `f2da0a9efb14` | 582 | `01a22a00-f011-7098-8a82-31399f463087` | `01a22a00-f281-262a-b747-55b8190e42e1` |
| `pr_reopened` | TodPunk | `f2da0a9efb14` | 597 | `01a22a02-eaaa-701e-a64a-a67bcd29cda5` | `01a22a02-efa7-5e3d-9eb2-44a26338effb` |
| `pr_merged` | TodPunk | `b2473ccf4809` | 641 | `01a22a07-a803-7328-9745-f88547f4f0ae` | `01a22a07-ae64-286d-ca60-cef7e3a14486` |

## PR opened on GitHub

Vcsstar PR [26](https://vcsstar.squizzlezig.com/xtestingx/mirror/pulls/26) and GitHub PR [25](https://github.com/xtestingx-catalyst/xtestingx-mirror/pull/25).

Initial head `b45c06e3afdd3d4ab83c3cbd95e622b9be634855`. Updated head `264325463c875eadaa0c3bc5e8e02e5d41dd55c8`. Initial base `89344dd0eb3933efeb42f9d40893abaf0451401b`. Merge commit `89c06f6ed9011e838d75c60658a551cc1a105880`.

| Vcsstar event | Actor | Revision | Journal sequence | Signed delivery ID | Reactorcide event or approval ID |
| --- | --- | --- | ---: | --- | --- |
| `pr_opened` | TodPunk | `b45c06e3afdd` | 414 | `01a229eb-ef6c-71ec-97f4-f628c6e945d4` | `01a229eb-f0b1-388e-a0f3-4e5ddc2fbed8` |
| `pr_comment` github-native<br>Local `01a229ec-0578-7782-ae19-2e7baec18e98`<br>GitHub `comment:25:7265609948` | reviewer | `b45c06e3afdd` | 417 | `01a229ec-0738-75bd-a3b1-56729e53746e` | `01a229ec-0b36-6848-a100-e9073b8d0c04` |
| `pr_comment` github-github<br>Local `130f1dc8-3d04-5ff2-ad39-11dac175404c`<br>GitHub `comment:25:7265583379` | TodPunk | `b45c06e3afdd` | 429 | `01a229ed-cbb0-767b-8038-21a42ae8f249` | `01a229ed-ccfa-dc05-eacf-bc1d319d03dd` |
| `pr_head_moved` | TodPunk | `264325463c87` | 451 | `01a229f1-0866-7155-907f-8056724304e9` | `01a229f1-10de-4ded-e895-7b06cacc4f0f` |
| `pr_review`<br>Local `01a229f1-2e6f-7093-a680-e0646a333d6b`<br>GitHub `review:25:6105764256` | reviewer | `264325463c87` | 454 | `01a229f1-2fc5-75fe-8c1f-eb15e556c2ed` | `01a229f1-3204-759b-1736-5838f68c4d1c` |
| `pr_closed` | TodPunk | `264325463c87` | 595 | `01a22a02-dec5-73da-ba31-4b794be7b0d7` | `01a22a02-e3fe-5120-fd38-489d4512f788` |
| `pr_reopened` | TodPunk | `264325463c87` | 622 | `01a22a04-d9b5-7085-b4f7-7583fe33947b` | `01a22a04-e142-fded-89c9-8c0556e7afe7` |
| `pr_merged` | TodPunk | `89c06f6ed901` | 660 | `01a22a13-0ae8-75fe-88a5-8aed581db8d4` | `01a22a13-1101-bbb5-9aa3-f9e54865a258` |

## Replay

The worker ran reconciliation again. Vcsstar resent the original PR-open and comment deliveries. The journal kept the same sequences and delivery IDs. Reactorcide kept the same evaluation and approval IDs. Each PR open started one evaluation. Each of the four command comments produced one approval.

## Earlier candidate

The first close test found a partial GitHub update. GitHub closed the PR and rejected the unchanged base field with HTTP 422. The next pass then imported the close after the local user reopened the PR. The updated exporter omits the base field unless the base changes. The close and reopen entries above are from the repeat test after this fix. The entries below are from diagnosis and setup.

| PR | Journal sequence | Event | Delivery ID | Reactorcide event ID |
| ---: | ---: | --- | --- | --- |
| 25 | 469 | `pr_closed` | `01a229f3-e68e-74a2-86e6-47944c63ad2a` | `01a229f3-e76e-db0b-57a7-08aac6ff3115` |
| 26 | 482 | `pr_closed` | `01a229f5-20d5-754e-a035-08ea158acf5d` | `01a229f5-239e-eb5d-8c78-895bd864e57c` |
| 25 | 484 | `pr_reopened` | `01a229f5-3894-713b-a98e-3a988091b126` | `01a229f5-3fed-afbe-2971-f6a576bff2a2` |
| 25 | 510 | `pr_closed` | `01a229f7-1439-773a-b2fb-cfa526f386ab` | `01a229f7-19e7-2b66-c286-97d86fbcb554` |
| 26 | 513 | `pr_reopened` | `01a229f7-1c31-72dc-a205-8717b2f2cfb0` | `01a229f7-2309-f147-7855-23010eaee12a` |
| 25 | 541 | `pr_reopened` | `01a229f9-bffa-7333-8322-fee8519adc95` | `01a229f9-c87b-d7e6-dc39-2b8a32d60770` |
| 25 | 554 | `pr_closed` | `01a229fb-b681-706e-9a0f-1cec10ea3edc` | `01a229fb-ba5e-b154-873e-778f679858d2` |
| 25 | 570 | `pr_reopened` | `01a229ff-dcd2-73d7-8800-ee69b9bda235` | `01a229ff-e56f-6fe2-c99f-a8e729cbf96f` |
