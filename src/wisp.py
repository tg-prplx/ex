"""Private stdin/stdout worker, embedded in ex. No listener or remote model code."""
import json
import sys
from queue import Queue
from threading import Thread

from mlx_lm import load, stream_generate

requests = Queue()


def read_requests():
    for line in sys.stdin.buffer:
        requests.put(json.loads(line))
    requests.put(False)  # EOF; JSON null just cancels the last prediction.


Thread(target=read_requests, daemon=True).start()
model, tokenizer = load("model")
markers = [tokenizer.convert_tokens_to_ids(f"<|fim_{part}|>") for part in ("prefix", "suffix", "middle")]
special = set(tokenizer.all_special_ids)

while (job := requests.get()) is not False:
    if not job or not requests.empty():
        continue
    serial, prefix, suffix = job
    # Leave room for all three markers and the prediction in Wisp's 2048 tokens.
    left = tokenizer.encode(prefix, add_special_tokens=False)[-1400:]
    right = tokenizer.encode(suffix, add_special_tokens=False)[:512]
    prompt = [markers[0], *left, markers[1], *right, markers[2]]
    text = ""
    for part in stream_generate(model, tokenizer, prompt, max_tokens=64):
        if not requests.empty() or (part.token in special and not part.finish_reason):
            break
        text += part.text
        if "\n\n" in text or text.count("\n") >= 4:
            break
    if requests.empty():
        print(json.dumps([serial, text]), flush=True)
