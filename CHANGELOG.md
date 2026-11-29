# Changelog

All notable changes to this crate are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- A short plainly stored frame is padded with DSD silence (`DSD_SILENCE`, 0x69), not zero
  bytes, which played as a click.
- A Rice-coded table shorter than its predictor order reads all of the predictor's start
  values, so the fields after it are read from the right place.

## [0.1.0]

First release: a DST frame decoder for 1 to 6 channels at any DSD rate, coded and plain
frames, shared or per-channel tables, plain or Rice-coded.
