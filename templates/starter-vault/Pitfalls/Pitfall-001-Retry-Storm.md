---
title: "Pitfall-001: Unbounded Retry Storms on Upstream Timeouts"
status: active
kind: pitfall
project: example-service
tags: [reliability, retries, incident, backoff]
trust: verified_human
review_after: 2027-06-01
---

# Pitfall-001: Unbounded Retry Storms on Upstream Timeouts

## Symptom

When an upstream dependency experiences transient latency spikes, synchronized immediate retries from [[Example-Service]] workers amplify load by 5x–10x and turn brief blips into prolonged outages.

## Root Cause

Fixed-interval retries without jitter or a shared retry budget cause all in-flight callers to wake up and hammer the degraded dependency simultaneously.

## Guardrail

1. Always cap retry attempts (max `3`) and enforce a hard per-call timeout.
2. Use **exponential backoff with full jitter** rather than fixed sleep intervals.
3. Prefer non-blocking degradation (returning cached state or a typed degraded status) over blocking interactive user or agent workflows.
4. Cross-reference storage and timeout architecture in [[ADR-001-Storage]].
