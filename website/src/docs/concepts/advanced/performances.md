---
category: concepts
slug: concepts/performances
title: Performance
description: How we track and optimize Yarn's performance.
sidebar:
  order: 6
---

Performance is a central focus of Yarn, especially in Yarn 6's Rust rewrite.

To track progress and catch regressions early, our CI runs automated benchmarks every few hours across all major package managers and fixtures (cold installs, warm caches, monorepos, and multiple platforms).

See all scenarios and historical trends on the [benchmarks dashboard](/benchmarks/).
