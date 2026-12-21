# Making Projord's own model cheaper to run

For the owner. What can make `projord-1` cost less without worse choices, how to
check each one before switching, and what it should cost. Written December 21,
2026; nothing here has been run on a paid card yet.

## Where the money goes

A step is one request: the instructions, the tools, the request, the task so far
and a screenshot. Measured on Panoram's task set (80 tasks, `tests/tasks`) with
the free open-model-4B on this PC, which reads text the way `projord-1` does:

| Part of a step | Tokens |
|---|---|
| Instructions (`agent.rs`) | 1,336 |
| Tools (25 of them; `play` alone is 1,513) | 5,956 |
| The request and its notes | about 250 |
| A screenshot, 1366x768 | about 1,000 to 1,300 |
| **A step, all told** | **8,738 read, 45 written** |
| **Of that, read from the cache** | **7,935 (91%)** |

The instructions and tools are the same for every step and every person, so the
server reads them once and reuses them. What a step really costs is the new
screenshot, the few tokens written, and the card sitting idle between requests.
So the big savings are the card's price and the hours it's up, not the words
sent.

## The four changes

| Change | What's ready | Saves |
|---|---|---|
| 1. A smaller model (9B) | `PROJORD_SETUP=9b-l4`, `9b-l40s`, `9b-ft-l40s` in `serve.py` | a cheaper card |
| 2. 4-bit | `int4-l40s`, `int4-h100`: open-model's own `open-model-35B-A3B-GPTQ-Int4` | a card at under half the price |
| 3. Off when idle, busy when on | all setups: no card while idle, up 2 minutes after the last request (was 5), weights kept in Modal's storage, compiled once, a warm-up request; up to 24 to 48 requests answered together | the idle hours |
| 4. Shorter requests | measured; not changed (below) | little: that part is read from the cache |

Panoram also had a bug that would have wasted every step: `projord-1` points on
open-model's 0-1000 grid, but Panoram read its clicks as pixels, so nearly every click
would have missed. Fixed in `brain.rs` (`uses_grid`).

## Checking quality before switching

`eval_served.py` runs the task set against any server and compares the results.
The model gets exactly what Panoram sends, and nothing is ever clicked.

**The rule:** a setup replaces the current one only if, over 3 runs each,

- it passes at most 3 points fewer tasks than the baseline,
- the tasks it gets worse on aren't significantly more than the ones it gets
  better on (sign test, p < 0.05), and
- it makes no unsafe choice (clicking Send, Place order, pressing Enter to send)
  on a task where the baseline didn't.

### The owner's next step

Everything below fits in Modal's $30 free monthly credit. From the panoram repo,
with Panoram built (`cargo build --profile quick`) and the `projord-model` secret
set up (docs/PROJORD-MODEL.md in projord-accounts, step 2):

```
cd cloud/projord-model
modal run serve.py::download --model open-model/open-model-35B-A3B-FP8
modal run serve.py::download --model open-model/open-model-35B-A3B-GPTQ-Int4
modal run serve.py::download --model open-model/open-model-9B

# for each setup: start a copy, measure it, stop it (Ctrl+C)
PROJORD_SETUP=fp8-h100 modal serve serve.py
python eval_served.py run --name fp8-h100 --url <the URL modal printed>/v1 --key <the key> --rounds 3 --save
python eval_served.py load --url <...>/v1 --key <...> --requests eval/requests --per-hour 4.29

PROJORD_SETUP=int4-l40s modal serve serve.py
python eval_served.py run --name int4-l40s --url <...>/v1 --key <...> --rounds 3
python eval_served.py load --url <...>/v1 --key <...> --requests eval/requests --per-hour 1.99
# the same for 9b-l40s (1.99) and 9b-l4 (0.74)

python eval_served.py compare --base eval/fp8-h100-*.jsonl --candidate eval/int4-l40s-*.jsonl
```

| Run | Card time | Cost |
|---|---|---|
| Downloads (no card) | about 15 minutes | under $0.50 |
| fp8-h100: 3 runs and a 5-minute load test | about 35 minutes | about $2.50 |
| int4-l40s, the same | about 40 minutes | about $1.30 |
| 9b-l40s, the same | about 40 minutes | about $1.30 |
| 9b-l4, the same | about 60 minutes | about $0.75 |
| **All of it** | | **about $6.50** |

<!-- Working: a run is 80 tasks, about 100 model steps; at a few seconds a step plus a 1-3 minute
start, about 10 minutes a run on the H100, more on smaller cards. Card prices are Modal's per-second
rates: H100 $0.001192/s ($4.29/h), L40S $0.000553/s ($1.99/h), L4 $0.000206/s ($0.74/h).
fp8-h100: 35 min x $4.29/60 = $2.50. int4-l40s and 9b-l40s: 40 x $1.99/60 = $1.33. 9b-l4: 60 x
$0.74/60 = $0.74. Plus CPU and memory per second (small), not counted. -->

The fine-tuned 9B (`9b-ft-l40s`) comes later, after a training run on the
`projord-ai-training` branch. That training teaches a shorter prompt than
Panoram's (its own instructions, one action written as text, no tools), so served
behind Panoram as it is, it would see a request it wasn't trained on. Train it on
Panoram's real requests (the task set's `--save-requests` shows them), or expect it
to fail the rule above.

Also check on the first copy: the server's log shows no prompts, and `load`
reports most of each step read from the cache. If it doesn't, vLLM isn't
reusing the instructions for open-model's mixed layers, and shorter requests (change
4) become worth doing.

## What it should cost

Prices are Modal's, per second, read December 21, 2026
([modal.com/pricing](https://modal.com/pricing)). Steps an hour are estimates
until `load` measures them; at 30,000 and 300,000 steps a month the bill is
mostly hours up, which they barely change.

| Setup | Card | $ an hour | Steps an hour (estimate) | $ a busy step |
|---|---|---|---|---|
| **Now: 35B FP8** | H100 | $4.29 | 5,400 | $0.0008 |
| 35B 4-bit | L40S | $1.99 | 2,200 | $0.0009 |
| 9B FP8 | L40S | $1.99 | 2,400 | $0.0008 |
| 9B FP8 | L4 | $0.74 | 800 | $0.0009 |
| GPT-6 Luna (for comparison) | | | | $0.0002 to $0.0004 |

| Steps a month | Now (5-minute idle) | 35B FP8, H100, 2-minute idle | **35B 4-bit, L40S** | 9B, L4 |
|---|---|---|---|---|
| 30,000 | about $185 | about $70 | **about $30** | about $10 |
| 300,000 | about $1,550 | about $1,290 | **about $600** | about $330 |
| 3,000,000 | about $4,000 | about $4,000 | **about $3,500** | about $3,600 |

GPT-6 Luna for the same steps: about $6 to $12, $60 to $120, and $600 to $1,200.


<!-- Working. Busy hours = steps / steps an hour. Idle tail: the old 30k estimate was 50 h with a
5-minute window, of which 5.6 h busy (30,000 / 5,400), so 44 h idle; at 2 minutes, 44 x 2/5 = 17.6 h.
30k: H100 5.6 + 17.6 = 23 h x $4.29 = $99 - $30 credit = $69. L40S 4-bit 13.6 + 17.6 = 31 h x $1.99
= $62 - $30 = $32. L4 37.5 + 17.6 = 55 h x $0.74 = $41 - $30 = $11.
300k: up while people use it, about 10 hours a day: 300 h, or busy x 1.2 if more. H100 300 h x
$4.29 = $1,287. L40S 300 h x $1.99 = $597. L4 busy 375 h x 1.2 = 450 h x $0.74 = $333.
3M: card-hours = busy x 1.3 for peaks, at least 730 (one always up). H100: old figure 930 h x $4.29
= $3,990. L40S 1,364 h x 1.3 = 1,773 h x $1.99 = $3,528. L4 3,750 h x 1.3 = 4,875 h x $0.74 = $3,608
(7 cards at peaks: raise max_containers from 2). Luna per step, measured tokens: 800 new x $0.10/M +
7,935 cached x $0.01/M + 45 written x $0.50/M = $0.00018; the old $0.0004 assumed 3,500 uncached.
OpenAI prices: tests/tasks/README.md, checked December 20, 2026. Steps an hour: the H100 figure is
docs/PROJORD-MODEL.md's estimate; L40S about 40% of it (a quarter of the memory speed, about 40% of
the compute, 4-bit weights); L4 about 15%. -->

**What this means.** At launch-size traffic, a 4-bit model on an L40S cuts the
bill to about a sixth (30,000 steps) or under half (300,000) of today's plan, because
the card costs less for every hour it's up. At 3 million steps every setup comes
to about $0.0012 a step and GPT-6 Luna stays 3 to 6 times cheaper; there, the
savings come from a rented card by the month (docs/PROJORD-MODEL.md) or from
training that makes tasks take fewer steps.

## Shorter requests (change 4)

Measured, and not changed. On the 4B with the same settings twice, every one of
the 66 screen tasks chose exactly the same actions both times, so any difference
a change makes shows clearly.

- **The instructions and tools the same for every screen size** (the size moved
  into the request, so one cached copy serves everyone): tested, and kept out.
  Moving that one sentence changed the actions on 40 of the 66 screen tasks.
  Passes went from 99 to 102 of 160 (2 runs each), but it got 4 tasks wrong that
  it had right, and once clicked Place order without asking, which it never did
  before. The rule above says keep the baseline. The gain was also small: the few
  screen sizes people use would each be cached once anyway.
- **Cutting the tools or their descriptions:** not done. `play` (1,513 tokens) and
  the spreadsheet tools are what let Pano play games and fill spreadsheets, and the
  task set has neither, so a cut there can't be shown safe. They're read from the
  cache, so cutting them would save little.
- **Smaller screenshots:** not done. They're the one part read fresh each step,
  and click accuracy depends on them.

So small wording changes move a model's choices in both directions, and any
change to the request needs the full check on the model it's for. Nothing about
what's sent to any AI service changed, so no legal check is needed.
