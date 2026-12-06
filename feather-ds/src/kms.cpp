// SPDX-License-Identifier: GPL-3.0-or-later
#include "kms.h"

#include "backlight.h"

#include "frontend/sdl/drm_uapi.h"  // DSperate's DRM UAPI structs: no libdrm or kernel headers needed
#include "panel_pick.h"
#include "panel_scale.h"

#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
#include <vector>

namespace feather {

namespace drmu = ds::sdl::drmu;

namespace {

constexpr uint32_t kFormatXrgb8888 = 0x34325258;  // 'XR24'

// Dumb-buffer ioctls DSperate's header does not carry (drm_mode.h).
struct MapDumb { uint32_t handle, pad; uint64_t offset; };
struct DestroyDumb { uint32_t handle; };
constexpr unsigned long kIoctlMapDumb = _IOWR('d', 0xB3, MapDumb);
constexpr unsigned long kIoctlDestroyDumb = _IOWR('d', 0xB4, DestroyDumb);

struct Candidate {
  uint32_t conn;
  uint32_t possible;  // CRTC bits of its encoders
  drmu::mode_modeinfo mode;
};

}  // namespace

std::string Kms::open() {
  std::string inherited;
  if (const char* v = std::getenv("FEATHER_DRM_FD")) {
    const int fd = std::atoi(v);
    if (fd > 2) {
      fcntl(fd, F_SETFD, FD_CLOEXEC);
      const std::string e = setup(fd);
      if (e.empty()) return {};
      inherited = "inherited display (fd " + std::to_string(fd) + "): " + e + "; ";
      // The inherited descriptor stays open for whoever passed it; just do not use it again.
      fd_ = -1;
    }
  }
  std::string last = "no /dev/dri/card*";
  for (int i = 0; i < 4; ++i) {
    const std::string path = "/dev/dri/card" + std::to_string(i);
    const int fd = ::open(path.c_str(), O_RDWR | O_CLOEXEC);
    if (fd < 0) continue;
    const std::string e = setup(fd);
    if (e.empty()) return {};
    last = path + ": " + e;
    ::close(fd);
    fd_ = -1;
  }
  return inherited + last;
}

std::string Kms::setup(int fd) {
  drmu::mode_card_res res = {};
  if (ioctl(fd, drmu::IOCTL_MODE_GETRESOURCES, &res) < 0) return std::string("resources: ") + std::strerror(errno);
  std::vector<uint32_t> conns(res.count_connectors), crtcs(res.count_crtcs), encs(res.count_encoders);
  res.connector_id_ptr = reinterpret_cast<uint64_t>(conns.data());
  res.crtc_id_ptr = reinterpret_cast<uint64_t>(crtcs.data());
  res.encoder_id_ptr = reinterpret_cast<uint64_t>(encs.data());
  res.count_fbs = 0;
  res.fb_id_ptr = 0;
  if (ioctl(fd, drmu::IOCTL_MODE_GETRESOURCES, &res) < 0) return std::string("resources: ") + std::strerror(errno);

  std::vector<Candidate> cands;
  for (uint32_t c : conns) {
    drmu::mode_get_connector gc = {};
    gc.connector_id = c;
    if (ioctl(fd, drmu::IOCTL_MODE_GETCONNECTOR, &gc) < 0) continue;
    std::vector<drmu::mode_modeinfo> modes(gc.count_modes);
    std::vector<uint32_t> cencs(gc.count_encoders);
    gc.modes_ptr = reinterpret_cast<uint64_t>(modes.data());
    gc.encoders_ptr = reinterpret_cast<uint64_t>(cencs.data());
    gc.count_props = 0;
    gc.props_ptr = 0;
    gc.prop_values_ptr = 0;
    if (ioctl(fd, drmu::IOCTL_MODE_GETCONNECTOR, &gc) < 0) continue;
    if (gc.connection != drmu::CONNECTOR_CONNECTED) continue;
    const drmu::mode_modeinfo* mode = nullptr;
    for (const drmu::mode_modeinfo& m : modes)
      if (m.hdisplay == kPanelW && m.vdisplay == kPanelH) { mode = &m; break; }
    if (!mode) continue;
    Candidate cand{c, 0, *mode};
    for (uint32_t e : cencs) {
      drmu::mode_get_encoder ge = {};
      ge.encoder_id = e;
      if (ioctl(fd, drmu::IOCTL_MODE_GETENCODER, &ge) == 0) cand.possible |= ge.possible_crtcs;
    }
    cands.push_back(cand);
  }
  std::vector<uint32_t> masks;
  for (const Candidate& c : cands) masks.push_back(c.possible);
  const auto pick = pick_panels(masks, crtcs.size());
  if (!pick) return "needs two connected " + std::to_string(kPanelW) + "x" + std::to_string(kPanelH) + " panels on separate CRTCs";

  fd_ = fd;
  const size_t chosen[2] = {pick->top, pick->bottom};
  const size_t crtc_idx[2] = {pick->top_crtc, pick->bottom_crtc};
  for (int i = 0; i < 2; ++i) {
    Panel& p = panels_[i];
    p.kms_ = this;
    p.id_ = static_cast<uint32_t>(i + 1);
    p.conn_ = cands[chosen[i]].conn;
    p.crtc_ = crtcs[crtc_idx[i]];
    p.w_ = kPanelW;
    p.h_ = kPanelH;
    if (const std::string e = make_buffers(p); !e.empty()) return e;
  }
  const drmu::mode_modeinfo& tm = cands[pick->top].mode;
  if (tm.htotal && tm.vtotal) refresh_hz_ = tm.clock * 1000.0 / (static_cast<double>(tm.htotal) * tm.vtotal);
  if (refresh_hz_ < 20.0) refresh_hz_ = 60.0;

  // Switch both panels on, black, with the first buffer showing. A mode set with the same mode on
  // a panel feather-init already woke changes nothing the panel would notice.
  for (int i = 0; i < 2; ++i) {
    Panel& p = panels_[i];
    drmu::mode_crtc sc = {};
    sc.crtc_id = p.crtc_;
    sc.fb_id = p.bufs_[0].fb;
    sc.mode = cands[chosen[i]].mode;
    sc.mode_valid = 1;
    sc.set_connectors_ptr = reinterpret_cast<uint64_t>(&p.conn_);
    sc.count_connectors = 1;
    if (ioctl(fd_, drmu::IOCTL_MODE_SETCRTC, &sc) < 0) return std::string("set crtc: ") + std::strerror(errno);
    p.bufs_[0].state = Panel::State::Shown;
    p.shown_ = 0;
  }
  // feather-init left every backlight at level 0 (enabling a panel switches its backlight on):
  // the levels are set once both panels show the game, so the two screens light up together.
  std::fprintf(stderr, "feather-ds: top panel connector %u crtc %u, bottom connector %u crtc %u, %ux%u at %.2f Hz\n", panels_[0].conn_,
               panels_[0].crtc_, panels_[1].conn_, panels_[1].crtc_, kPanelW, kPanelH, refresh_hz_);
  return {};
}

std::string Kms::make_buffers(Panel& p) {
  for (Panel::Buf& b : p.bufs_) {
    drmu::mode_create_dumb cd = {};
    cd.width = p.w_;
    cd.height = p.h_;
    cd.bpp = 32;
    if (ioctl(fd_, drmu::IOCTL_MODE_CREATE_DUMB, &cd) < 0) return std::string("dumb buffer: ") + std::strerror(errno);
    b.handle = cd.handle;
    b.bytes = static_cast<size_t>(cd.size);
    p.pitch_ = cd.pitch;
    drmu::mode_fb_cmd2 f = {};
    f.width = p.w_;
    f.height = p.h_;
    f.pixel_format = kFormatXrgb8888;
    f.handles[0] = cd.handle;
    f.pitches[0] = cd.pitch;
    if (ioctl(fd_, drmu::IOCTL_MODE_ADDFB2, &f) < 0) return std::string("framebuffer: ") + std::strerror(errno);
    b.fb = f.fb_id;
    MapDumb md = {};
    md.handle = cd.handle;
    if (ioctl(fd_, kIoctlMapDumb, &md) < 0) return std::string("map dumb buffer: ") + std::strerror(errno);
    void* m = mmap(nullptr, b.bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd_, static_cast<off_t>(md.offset));
    if (m == MAP_FAILED) return std::string("mmap: ") + std::strerror(errno);
    b.px = static_cast<uint32_t*>(m);
    std::memset(b.px, 0, b.bytes);
  }
  return {};
}

void Kms::drop(Panel& p) {
  for (Panel::Buf& b : p.bufs_) {
    if (b.fb) { unsigned int id = b.fb; ioctl(fd_, drmu::IOCTL_MODE_RMFB, &id); }
    if (b.px) munmap(b.px, b.bytes);
    if (b.handle) { DestroyDumb d{b.handle}; ioctl(fd_, kIoctlDestroyDumb, &d); }
    b = Panel::Buf{};
  }
}

Kms::~Kms() {
  if (fd_ < 0) return;
  settle();
  for (Panel& p : panels_) drop(p);
  // The descriptor itself is left open: it may be feather-init's inherited one, closed with the process.
}

void Kms::settle() {
  for (int tries = 0; tries < 4 && (panels_[0].pending_ >= 0 || panels_[1].pending_ >= 0); ++tries)
    if (!pump(true)) break;
}

bool Kms::pump(bool block) {
  pollfd pf = {fd_, POLLIN, 0};
  const int r = poll(&pf, 1, block ? 1000 : 0);
  if (r < 0) return errno == EINTR;
  if (r == 0) {
    if (!block) return true;
    std::fprintf(stderr, "feather-ds: no page flip completed in 1 s\n");
    return false;
  }
  alignas(8) char buf[512];
  const ssize_t n = read(fd_, buf, sizeof buf);
  if (n <= 0) return true;
  for (ssize_t off = 0; off + static_cast<ssize_t>(sizeof(drmu::event)) <= n;) {
    drmu::event e;
    std::memcpy(&e, buf + off, sizeof e);
    if (e.length < sizeof(drmu::event) || off + static_cast<ssize_t>(e.length) > n) break;
    if (e.type == drmu::EVENT_FLIP_COMPLETE && e.length >= sizeof(drmu::event_vblank)) {
      drmu::event_vblank v;
      std::memcpy(&v, buf + off, sizeof v);
      for (Panel& p : panels_)
        if (v.user_data == p.id_) { p.retire(); break; }
    }
    off += static_cast<ssize_t>(e.length);
  }
  return true;
}

uint32_t* Panel::begin() {
  if (dead_ || !kms_) return nullptr;
  kms_->pump(false);
  for (;;) {
    for (int i = 0; i < kBufs; ++i)
      if (bufs_[i].state == State::Free) {
        bufs_[i].state = State::Drawing;
        cur_ = i;
        return bufs_[i].px;
      }
    // All taken: the wait for the pending flip is the vblank pacing.
    if (pending_ < 0) { std::fprintf(stderr, "feather-ds: no free display buffer\n"); dead_ = true; return nullptr; }
    if (!kms_->pump(true) || dead_) { dead_ = true; return nullptr; }
  }
}

void Panel::end() {
  if (dead_ || cur_ < 0) return;
  const int i = cur_;
  cur_ = -1;
  if (pending_ >= 0) {  // one flip per CRTC at a time; retire() issues this one
    bufs_[i].state = State::Queued;
    queued_ = i;
    return;
  }
  if (!flip(i)) dead_ = true;
}

bool Panel::flip(int i) {
  drmu::mode_crtc_page_flip pf = {};
  pf.crtc_id = crtc_;
  pf.fb_id = bufs_[i].fb;
  pf.flags = drmu::PAGE_FLIP_EVENT;
  pf.user_data = id_;
  if (ioctl(kms_->fd_, drmu::IOCTL_MODE_PAGE_FLIP, &pf) < 0) {
    std::fprintf(stderr, "feather-ds: page flip: %s\n", std::strerror(errno));
    bufs_[i].state = State::Free;
    return false;
  }
  bufs_[i].state = State::Pending;
  pending_ = i;
  ++flips_;
  if (report_) report_->note_flip();
  // The flip is applied by a kernel worker queued on this core. Under a real-time thread that keeps
  // the core for the whole frame it does not run before the next vblank, and every flip then takes
  // two refreshes. One yield as a normal task lets it write the flip now (DSperate's display_drm.cpp).
  int policy = 0;
  sched_param sp{};
  if (pthread_getschedparam(pthread_self(), &policy, &sp) == 0 && (policy == SCHED_RR || policy == SCHED_FIFO)) {
    sched_param zero{};
    if (pthread_setschedparam(pthread_self(), SCHED_OTHER, &zero) == 0) {
      sched_yield();
      pthread_setschedparam(pthread_self(), policy, &sp);
    }
  }
  return true;
}

void Panel::retire() {
  if (pending_ < 0) return;
  if (shown_ >= 0) bufs_[shown_].state = State::Free;
  shown_ = pending_;
  bufs_[shown_].state = State::Shown;
  pending_ = -1;
  ++retired_;
  if (retired_ >= light_at_ && !shown_game_) {
    shown_game_ = true;
    kms_->panel_shown();
  }
  if (queued_ >= 0) {
    const int q = queued_;
    queued_ = -1;
    if (!flip(q)) dead_ = true;
  }
}

void Kms::content_ready() {
  if (content_) return;
  content_ = true;
  // The frame being drawn is flipped after those in flight and the one queued: lit only once it
  // is on screen, so no earlier (white) frame is ever shown lit.
  for (Panel& p : panels_) p.light_at_ = p.flips_ + (p.queued_ >= 0 ? 1 : 0) + 1;
}

void Kms::panel_shown() {
  if (lit_ || !panels_[0].shown_game_ || !panels_[1].shown_game_) return;
  lit_ = true;
  backlight::light();
  std::fprintf(stderr, "feather-ds: both screens lit at %.3fs since power-on\n", since_power_on());
}

}  // namespace feather
