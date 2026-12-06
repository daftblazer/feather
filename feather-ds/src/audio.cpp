// SPDX-License-Identifier: GPL-3.0-or-later
#include "audio.h"

#include <alsa/asoundlib.h>

#include <algorithm>
#include <cstdio>
#include <dirent.h>

namespace feather {

namespace {
constexpr unsigned kBufferUs = 60000;  // ALSA's own buffer; the ring holds the rest of the latency
constexpr unsigned kPeriodUs = 10000;
}  // namespace

struct Audio::Pcm {
  snd_pcm_t* h = nullptr;
};

std::vector<std::string> sound_card_ids() {
  std::vector<std::string> ids;
  if (DIR* d = opendir("/sys/class/sound")) {
    while (const dirent* e = readdir(d)) {
      if (std::string(e->d_name).rfind("card", 0) != 0) continue;
      const std::string path = std::string("/sys/class/sound/") + e->d_name + "/id";
      if (FILE* f = std::fopen(path.c_str(), "r")) {
        char id[64] = {};
        if (std::fgets(id, sizeof id, f)) {
          std::string s(id);
          while (!s.empty() && (s.back() == '\n' || s.back() == ' ')) s.pop_back();
          if (!s.empty()) ids.push_back(s);
        }
        std::fclose(f);
      }
    }
    closedir(d);
  }
  std::sort(ids.begin(), ids.end());
  return ids;
}

std::string Audio::open(double rate, double trim) {
  const std::string id = pick_card_id(sound_card_ids());
  if (id.empty()) return "no sound card";
  // Raw hardware first, the converting plug layer if the codec refuses the parameters.
  std::string last;
  snd_pcm_t* h = nullptr;
  size_t period = 0;
  const std::string names[] = {"hw:CARD=" + id, "plughw:CARD=" + id};
  for (const std::string& name : names) {
    if (int e = snd_pcm_open(&h, name.c_str(), SND_PCM_STREAM_PLAYBACK, 0); e < 0) { last = name + ": " + snd_strerror(e); h = nullptr; continue; }
    snd_pcm_hw_params_t* hw;
    snd_pcm_hw_params_alloca(&hw);
    unsigned r = kOutRate, buffer_us = kBufferUs, period_us = kPeriodUs;
    int dir = 0;
    snd_pcm_uframes_t buffer = 0, per = 0;
    int e = snd_pcm_hw_params_any(h, hw);
    if (e >= 0) e = snd_pcm_hw_params_set_access(h, hw, SND_PCM_ACCESS_RW_INTERLEAVED);
    if (e >= 0) e = snd_pcm_hw_params_set_format(h, hw, SND_PCM_FORMAT_S16_LE);
    if (e >= 0) e = snd_pcm_hw_params_set_channels(h, hw, 2);
    if (e >= 0) e = snd_pcm_hw_params_set_rate_near(h, hw, &r, nullptr);
    if (e >= 0) e = snd_pcm_hw_params_set_buffer_time_near(h, hw, &buffer_us, &dir);
    if (e >= 0) e = snd_pcm_hw_params_set_period_time_near(h, hw, &period_us, &dir);
    if (e >= 0) e = snd_pcm_hw_params(h, hw);
    if (e >= 0 && r != kOutRate) { last = name + ": the codec runs at " + std::to_string(r) + " Hz"; e = 0; snd_pcm_close(h); h = nullptr; continue; }
    if (e >= 0) e = snd_pcm_hw_params_get_buffer_size(hw, &buffer);
    if (e >= 0) e = snd_pcm_hw_params_get_period_size(hw, &per, &dir);
    if (e >= 0) {
      // Start once the buffer is full of the silence the drain thread writes first.
      snd_pcm_sw_params_t* sw;
      snd_pcm_sw_params_alloca(&sw);
      e = snd_pcm_sw_params_current(h, sw);
      if (e >= 0) e = snd_pcm_sw_params_set_start_threshold(h, sw, buffer);
      if (e >= 0) e = snd_pcm_sw_params(h, sw);
    }
    if (e < 0) { last = name + ": " + snd_strerror(e); snd_pcm_close(h); h = nullptr; continue; }
    period = per;
    break;
  }
  if (!h) return last;
  pcm_ = new Pcm{h};
  nominal_ = rate / kOutRate;
  step_ = nominal_;
  drc_ = Drc(trim);
  stop_ = false;
  thread_ = std::thread([this, period] { drain_loop(period); });
  return {};
}

void Audio::drain_loop(size_t period) {
  std::vector<int16_t> chunk(period * 2);
  while (!stop_.load(std::memory_order_relaxed)) {
    {
      std::lock_guard<std::mutex> l(mu_);
      ring_.pop(chunk.data(), chunk.size());
    }
    const int16_t* p = chunk.data();
    snd_pcm_uframes_t left = period;
    while (left > 0 && !stop_.load(std::memory_order_relaxed)) {
      const snd_pcm_sframes_t n = snd_pcm_writei(pcm_->h, p, left);
      if (n < 0) {
        // The kernel side ran dry (this thread was starved): restart and carry on.
        { std::lock_guard<std::mutex> l(mu_); ++ring_.underruns; }
        if (snd_pcm_recover(pcm_->h, static_cast<int>(n), 1) < 0) return;
        continue;
      }
      p += static_cast<size_t>(n) * 2;
      left -= static_cast<snd_pcm_uframes_t>(n);
    }
  }
}

void Audio::push(const int16_t* frames, size_t count) {
  if (!pcm_) return;
  size_t fill;
  {
    std::lock_guard<std::mutex> l(mu_);
    fill = ring_.frames();
  }
  step_ = drc_.step(nominal_, fill, kTargetFrames, kRingFrames);
  scratch_.clear();
  resampler_.process(frames, count, step_, scratch_);
  std::lock_guard<std::mutex> l(mu_);
  ring_.push(scratch_.data(), scratch_.size());
}

AudioStats Audio::take_stats() {
  std::lock_guard<std::mutex> l(mu_);
  const AudioStats s{ring_.underruns, ring_.min_fill, ring_.max_fill};
  ring_.reset_stats();
  return s;
}

void Audio::close() {
  if (!pcm_) return;
  stop_ = true;
  if (thread_.joinable()) thread_.join();
  snd_pcm_close(pcm_->h);
  delete pcm_;
  pcm_ = nullptr;
}

Audio::~Audio() { close(); }

}  // namespace feather
