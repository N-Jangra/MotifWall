#!/usr/bin/env python3
"""Measures motifd's CPU, RAM and GPU use while playing one file.

Runs its own daemon on another port with a temporary config, and pauses an
already running wallpaper meanwhile so the two do not share the GPU.

    bench/bench.py VIDEO [NAME='style args' ...]
"""
import json, os, shutil, subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("BENCH_BIN", f"{ROOT}/target/release")
MOTIFD = f"{BIN}/motifd"
CLI = f"{BIN}/motifwall"
TICK = os.sysconf("SC_CLK_TCK")
SECONDS = int(os.environ.get("BENCH_SECONDS", "15"))


def cli(*args, port=None):
    env = dict(os.environ, MOTIFWALL_SOCKET=f"/tmp/motifwall-bench-{port}.sock") if port else os.environ
    return subprocess.run([CLI, *args], env=env, capture_output=True, text=True)


def family(pid):
    """The daemon and its ffmpeg children."""
    kids = subprocess.run(["pgrep", "-P", str(pid)], capture_output=True, text=True).stdout.split()
    return [pid] + [int(k) for k in kids]


def cpu_ticks(pid):
    try:
        fields = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
        return int(fields[11]) + int(fields[12])
    except OSError:
        return 0


def rss_mb(pid):
    try:
        # PSS splits shared libraries between the processes using them.
        for line in open(f"/proc/{pid}/smaps_rollup"):
            if line.startswith("Pss:"):
                return int(line.split()[1]) / 1024
    except OSError:
        pass
    return 0


def gpu(pids):
    """(total GPU %, our shader %, our video memory MB), or None without nvidia-smi."""
    if not shutil.which("nvidia-smi"):
        return None
    total = subprocess.run(["nvidia-smi", "--query-gpu=utilization.gpu,power.draw,clocks.sm",
                            "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout
    total, power, clock = (float(x) if x.strip()[:1].isdigit() else 0.0 for x in total.split(","))
    rows = subprocess.run(["nvidia-smi", "pmon", "-c", "1", "-s", "um"], capture_output=True, text=True).stdout
    header, shader, memory = [], 0.0, 0.0
    for line in rows.splitlines():
        parts = line.split()
        if line.startswith("# gpu"):
            header = parts[1:]
        elif header and len(parts) >= len(header) and parts[1].isdigit() and int(parts[1]) in pids:
            row = dict(zip(header, parts))
            number = lambda k: float(row[k]) if row.get(k, "-") != "-" else 0.0
            shader += number("sm")
            memory += number("fb")
    return total, shader, memory, power, clock


def sample(pid):
    pids = family(pid)
    before = {p: cpu_ticks(p) for p in pids}
    start = time.time()
    gpus, ram = [], []
    while time.time() - start < SECONDS:
        ram.append(sum(rss_mb(p) for p in family(pid)))
        g = gpu(set(family(pid)))
        if g:
            gpus.append(g)
        time.sleep(1)
    elapsed = time.time() - start
    cpu = sum(cpu_ticks(p) - t for p, t in before.items()) / TICK / elapsed * 100
    result = {"cpu_percent_of_one_core": round(cpu), "ram_mb": round(max(ram))}
    if gpus:
        avg = lambda i: sum(g[i] for g in gpus) / len(gpus)
        result.update(gpu_total_percent=round(avg(0)), gpu_motifd_percent=round(avg(1)),
                      vram_mb=round(max(g[2] for g in gpus)),
                      gpu_power_w=round(avg(3), 1), gpu_clock_mhz=round(avg(4)))
    return result


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    video = os.path.abspath(os.path.expanduser(sys.argv[1]))
    cases = [a.split("=", 1) for a in sys.argv[2:]] or [["default", ""]]
    status = cli("status")
    was_playing = status.returncode == 0 and "PAUSED (" not in status.stdout
    if was_playing:
        cli("pause")
    port = 47901
    results = {}
    try:
        time.sleep(3)
        g = gpu(set())
        results["idle (wallpaper paused)"] = {"gpu_total_percent": g[0], "gpu_power_w": g[3], "gpu_clock_mhz": g[4]} if g else {}
        for name, args in cases:
            with tempfile.TemporaryDirectory() as tmp:
                env = dict(os.environ, MOTIFWALL_SOCKET=f"/tmp/motifwall-bench-{port}.sock")
                daemon = subprocess.Popen([MOTIFD, "--config", f"{tmp}/config.toml"], env=env,
                                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                try:
                    time.sleep(3)
                    commands = [["smart-pause", "--rule", "disabled", "--battery", "keep"]]
                    commands += [c.split() for c in args.split(";") if c.strip()]
                    commands.append(["set", video])
                    for command in commands:
                        r = cli(*command, port=port)
                        if r.returncode:
                            sys.exit(f"{name}: {command}: {r.stderr}")
                    time.sleep(int(os.environ.get("BENCH_WARMUP", "8")))
                    results[name] = sample(daemon.pid)
                    print(name, json.dumps(results[name]), flush=True)
                finally:
                    cli("stop", port=port)
                    daemon.wait(timeout=20)
    finally:
        if was_playing:
            cli("resume")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
