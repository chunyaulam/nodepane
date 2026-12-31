#include <dirent.h>
#include <drm_mode.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

static int g_fd = -1;
static uint32_t g_conn_id = 0;
static uint32_t g_dpms_prop_id = 0;

static int g_ext_fd = -1;
static uint32_t g_ext_crtc_id = 0;
static uint32_t g_ext_conn_id = 0;
static uint32_t g_ext_fb_id = 0;
static uint32_t g_ext_bo_handle = 0;

static int find_drm_master_fd(const char *card_path) {
    int is_auto = (card_path == NULL || card_path[0] == '\0' || strcmp(card_path, "auto") == 0);

    DIR *d = opendir("/proc/self/fd");
    if (!d) return -1;
    struct dirent *ent;
    char linkpath[128], target[256];
    int found = -1;
    while ((ent = readdir(d)) != NULL) {
        if (ent->d_name[0] == '.') continue;
        snprintf(linkpath, sizeof(linkpath), "/proc/self/fd/%s", ent->d_name);
        ssize_t n = readlink(linkpath, target, sizeof(target) - 1);
        if (n <= 0) continue;
        target[n] = '\0';
        int match = is_auto
            ? (strncmp(target, "/dev/dri/card", 13) == 0)
            : (strcmp(target, card_path) == 0);
        if (match) {
            int fd = atoi(ent->d_name);
            drmModeRes *res = drmModeGetResources(fd);
            if (res) {
                drmModeFreeResources(res);
                found = fd;
                break;
            }
        }
    }
    closedir(d);
    return found;
}

static int set_dpms_on_connector(int fd, drmModeConnector *conn, uint64_t mode) {
    int rc = -3;
    for (int p = 0; p < conn->count_props; p++) {
        drmModePropertyRes *prop = drmModeGetProperty(fd, conn->props[p]);
        if (!prop) continue;
        if (strcmp(prop->name, "DPMS") == 0) {
            rc = drmModeConnectorSetProperty(fd, conn->connector_id, prop->prop_id, mode);
            if (rc == 0) {
                g_fd = fd;
                g_conn_id = conn->connector_id;
                g_dpms_prop_id = prop->prop_id;
            }
            drmModeFreeProperty(prop);
            break;
        }
        drmModeFreeProperty(prop);
    }
    return rc;
}

static int try_set_on_fd(int fd, uint64_t mode) {
    drmModeRes *res = drmModeGetResources(fd);
    if (!res) return -2;
    int rc = -3;
    uint32_t fallback_conn_id = 0;

    /* Prefer internal DSI connector so phone screen sleep/wake never toggles DP-1. */
    for (int i = 0; i < res->count_connectors; i++) {
        drmModeConnector *conn = drmModeGetConnector(fd, res->connectors[i]);
        if (!conn) continue;
        if (conn->connection == DRM_MODE_CONNECTED) {
            if (conn->connector_type == DRM_MODE_CONNECTOR_DSI) {
                rc = set_dpms_on_connector(fd, conn, mode);
                drmModeFreeConnector(conn);
                if (rc == 0) {
                    drmModeFreeResources(res);
                    return 0;
                }
                continue;
            }
            if (fallback_conn_id == 0)
                fallback_conn_id = conn->connector_id;
        }
        drmModeFreeConnector(conn);
    }

    if (fallback_conn_id != 0) {
        drmModeConnector *conn = drmModeGetConnector(fd, fallback_conn_id);
        if (conn) {
            rc = set_dpms_on_connector(fd, conn, mode);
            drmModeFreeConnector(conn);
        }
    }

    drmModeFreeResources(res);
    return rc;
}

int nodepane_drm_set_dpms(int on, const char *card_path) {
    uint64_t mode = on ? (uint64_t)DRM_MODE_DPMS_ON : (uint64_t)DRM_MODE_DPMS_OFF;

    /* Fast path: cached DRM master fd + connector + DPMS prop id */
    if (g_fd >= 0 && g_conn_id != 0 && g_dpms_prop_id != 0) {
        int rc = drmModeConnectorSetProperty(g_fd, g_conn_id, g_dpms_prop_id, mode);
        if (rc == 0) return 0;
        g_fd = -1;
        g_conn_id = 0;
        g_dpms_prop_id = 0;
    }

    int fd = find_drm_master_fd(card_path);
    if (fd < 0) return -4;
    return try_set_on_fd(fd, mode);
}

static int is_ext_connector_type(uint32_t t) {
    return t == DRM_MODE_CONNECTOR_DisplayPort ||
           t == DRM_MODE_CONNECTOR_HDMIA ||
           t == DRM_MODE_CONNECTOR_HDMIB ||
           t == DRM_MODE_CONNECTOR_eDP;
}

static unsigned int mode_vrefresh(const drmModeModeInfo *m) {
    if (m->vrefresh) return m->vrefresh;
    if (m->htotal && m->vtotal) {
        uint64_t denom = (uint64_t)m->htotal * (uint64_t)m->vtotal;
        return (unsigned int)(((uint64_t)m->clock * 1000ULL + denom / 2) / denom);
    }
    return 0;
}

static void destroy_dumb_fb(int fd, uint32_t fb_id, uint32_t bo_handle) {
    if (fd < 0) return;
    if (fb_id)
        drmModeRmFB(fd, fb_id);
    if (bo_handle) {
        struct drm_mode_destroy_dumb dreq = { .handle = bo_handle };
        ioctl(fd, DRM_IOCTL_MODE_DESTROY_DUMB, &dreq);
    }
}

static int set_connector_dpms(int fd, uint32_t conn_id, uint64_t dpms_mode) {
    drmModeConnector *conn = drmModeGetConnector(fd, conn_id);
    if (!conn) return -ENOENT;
    int rc = -ENOENT;
    for (int p = 0; p < conn->count_props; p++) {
        drmModePropertyRes *prop = drmModeGetProperty(fd, conn->props[p]);
        if (!prop) continue;
        if (strcmp(prop->name, "DPMS") == 0) {
            rc = drmModeConnectorSetProperty(fd, conn->connector_id, prop->prop_id, dpms_mode);
            drmModeFreeProperty(prop);
            break;
        }
        drmModeFreeProperty(prop);
    }
    drmModeFreeConnector(conn);
    return rc;
}

static int create_dumb_fb(int fd, uint32_t w, uint32_t h, uint32_t *fb_out, uint32_t *handle_out) {
    struct drm_mode_create_dumb creq;
    memset(&creq, 0, sizeof(creq));
    creq.width = w;
    creq.height = h;
    creq.bpp = 32;
    if (ioctl(fd, DRM_IOCTL_MODE_CREATE_DUMB, &creq) < 0)
        return -errno;

    uint32_t fb_id = 0;
    if (drmModeAddFB(fd, w, h, 24, 32, creq.pitch, creq.handle, &fb_id) < 0) {
        int err = -errno;
        destroy_dumb_fb(fd, 0, creq.handle);
        return err;
    }

    struct drm_mode_map_dumb mreq;
    memset(&mreq, 0, sizeof(mreq));
    mreq.handle = creq.handle;
    if (ioctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &mreq) == 0) {
        void *map = mmap(0, creq.size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, mreq.offset);
        if (map != MAP_FAILED) {
            static const uint32_t bars[7] = {
                0x00e2e8f0, 0x00facc15, 0x0022d3ee, 0x0034d399,
                0x00e879f9, 0x00f87171, 0x003b82f6
            };
            uint32_t band_y0 = (h * 2) / 5;
            uint32_t band_y1 = (h * 3) / 5;
            for (uint32_t y = 0; y < h; y++) {
                uint32_t *row = (uint32_t *)((uint8_t *)map + (size_t)y * creq.pitch);
                if (y < 8 || y + 8 >= h) {
                    for (uint32_t x = 0; x < w; x++)
                        row[x] = 0x0038bdf8;
                } else if (y >= band_y0 && y < band_y1) {
                    for (uint32_t x = 0; x < w; x++) {
                        uint32_t idx = (uint32_t)(((uint64_t)x * 7) / (w ? w : 1));
                        if (idx > 6) idx = 6;
                        row[x] = bars[idx];
                    }
                } else {
                    for (uint32_t x = 0; x < w; x++)
                        row[x] = 0x000d1320;
                }
            }
            munmap(map, creq.size);
        }
    }

    *fb_out = fb_id;
    *handle_out = creq.handle;
    return 0;
}

static int find_best_mode(drmModeConnector *conn, uint32_t tw, uint32_t th, unsigned int thz,
                          unsigned int max_hz, int exact_only) {
    int best = -1;
    unsigned int best_hz = 0;

    for (int i = 0; i < conn->count_modes; i++) {
        const drmModeModeInfo *m = &conn->modes[i];
        if (m->flags & DRM_MODE_FLAG_INTERLACE) continue;
        unsigned int hz = mode_vrefresh(m);
        if (max_hz > 0 && hz > max_hz) continue;
        if (m->hdisplay == tw && m->vdisplay == th) {
            if (hz == thz) return i;
            if (best < 0 ||
                (hz <= thz && (best_hz > thz || hz > best_hz)) ||
                (best_hz > thz && hz < best_hz)) {
                best = i;
                best_hz = hz;
            }
        }
    }
    if (best >= 0 || exact_only) return best;

    /* Fallback to preferred mode or first non-interlaced mode */
    for (int i = 0; i < conn->count_modes; i++) {
        if ((conn->modes[i].flags & DRM_MODE_FLAG_INTERLACE) == 0 &&
            (conn->modes[i].type & DRM_MODE_TYPE_PREFERRED))
            return i;
    }
    for (int i = 0; i < conn->count_modes; i++) {
        if ((conn->modes[i].flags & DRM_MODE_FLAG_INTERLACE) == 0)
            return i;
    }
    return conn->count_modes > 0 ? 0 : -1;
}

static int commit_ext_mode(int fd, uint32_t crtc_id, uint32_t conn_id,
                           const drmModeModeInfo *mode,
                           char *label_out, int label_cap) {
    uint32_t new_fb = 0, new_handle = 0;
    int rc = create_dumb_fb(fd, mode->hdisplay, mode->vdisplay, &new_fb, &new_handle);
    if (rc < 0) return rc;

    /* Force a clean Off -> pause -> On cycle so DP-to-HDMI bridges re-lock. */
    drmModeSetCrtc(fd, crtc_id, 0, 0, 0, NULL, 0, NULL);
    usleep(300000);

    drmModeModeInfo m = *mode;
    if (drmModeSetCrtc(fd, crtc_id, new_fb, 0, 0, &conn_id, 1, &m) < 0) {
        int err = -errno;
        destroy_dumb_fb(fd, new_fb, new_handle);
        return err;
    }
    set_connector_dpms(fd, conn_id, (uint64_t)DRM_MODE_DPMS_ON);

    if (g_ext_fd >= 0 && (g_ext_fb_id || g_ext_bo_handle)) {
        destroy_dumb_fb(g_ext_fd, g_ext_fb_id, g_ext_bo_handle);
    }
    g_ext_fd = fd;
    g_ext_crtc_id = crtc_id;
    g_ext_conn_id = conn_id;
    g_ext_fb_id = new_fb;
    g_ext_bo_handle = new_handle;

    if (label_out && label_cap > 0) {
        snprintf(label_out, (size_t)label_cap, "%ux%u@%u",
                 mode->hdisplay, mode->vdisplay, mode_vrefresh(mode));
    }
    return 0;
}

int nodepane_drm_ext_cleanup(const char *card_path) {
    int fd = g_ext_fd;
    if (fd < 0) fd = find_drm_master_fd(card_path);
    if (fd >= 0) {
        if (g_ext_crtc_id)
            drmModeSetCrtc(fd, g_ext_crtc_id, 0, 0, 0, NULL, 0, NULL);
        if (g_ext_fb_id || g_ext_bo_handle)
            destroy_dumb_fb(fd, g_ext_fb_id, g_ext_bo_handle);
    }
    g_ext_crtc_id = 0;
    g_ext_conn_id = 0;
    g_ext_fb_id = 0;
    g_ext_bo_handle = 0;
    g_ext_fd = -1;
    return 0;
}

/*
 * preset: 0=Off, 1=720p@60, 2=1080p@60, 3=1440p@60, 4=4K@60 (fallback 4K@30)
 * Returns: 0 on success, 1 if no external display connected, <0 on error.
 */
int nodepane_drm_ext_set_mode(const char *card_path, int preset, char *label_out, int label_cap) {
    if (label_out && label_cap > 0) label_out[0] = '\0';

    int fd = find_drm_master_fd(card_path);
    if (fd < 0) return -ENODEV;

    drmModeRes *res = drmModeGetResources(fd);
    if (!res) return -EIO;

    uint32_t dsi_crtc_id = 0;
    drmModeConnector *ext_conn = NULL;

    for (int i = 0; i < res->count_connectors; i++) {
        drmModeConnector *conn = drmModeGetConnector(fd, res->connectors[i]);
        if (!conn) continue;
        if (conn->connection == DRM_MODE_CONNECTED) {
            if (conn->connector_type == DRM_MODE_CONNECTOR_DSI && conn->encoder_id) {
                drmModeEncoder *enc = drmModeGetEncoder(fd, conn->encoder_id);
                if (enc) {
                    if (enc->crtc_id) dsi_crtc_id = enc->crtc_id;
                    drmModeFreeEncoder(enc);
                }
            } else if (!ext_conn && is_ext_connector_type(conn->connector_type)) {
                ext_conn = conn;
                continue;
            }
        }
        drmModeFreeConnector(conn);
    }

    if (!ext_conn) {
        drmModeFreeResources(res);
        nodepane_drm_ext_cleanup(card_path);
        return 1;
    }

    /* Choose a CRTC distinct from the internal DSI CRTC. */
    uint32_t dp_crtc_id = 0;
    if (ext_conn->encoder_id) {
        drmModeEncoder *enc = drmModeGetEncoder(fd, ext_conn->encoder_id);
        if (enc) {
            if (enc->crtc_id && enc->crtc_id != dsi_crtc_id)
                dp_crtc_id = enc->crtc_id;
            drmModeFreeEncoder(enc);
        }
    }
    if (!dp_crtc_id) {
        for (int e = 0; e < ext_conn->count_encoders && !dp_crtc_id; e++) {
            drmModeEncoder *enc = drmModeGetEncoder(fd, ext_conn->encoders[e]);
            if (!enc) continue;
            for (int c = 0; c < res->count_crtcs; c++) {
                if ((enc->possible_crtcs & (1u << c)) && res->crtcs[c] != dsi_crtc_id) {
                    dp_crtc_id = res->crtcs[c];
                    break;
                }
            }
            drmModeFreeEncoder(enc);
        }
    }

    if (!dp_crtc_id) {
        drmModeFreeConnector(ext_conn);
        drmModeFreeResources(res);
        return -ENOSPC;
    }

    if (preset == 0) {
        drmModeSetCrtc(fd, dp_crtc_id, 0, 0, 0, NULL, 0, NULL);
        set_connector_dpms(fd, ext_conn->connector_id, (uint64_t)DRM_MODE_DPMS_OFF);
        if (g_ext_fd >= 0 && (g_ext_fb_id || g_ext_bo_handle)) {
            destroy_dumb_fb(g_ext_fd, g_ext_fb_id, g_ext_bo_handle);
        }
        g_ext_fb_id = 0;
        g_ext_bo_handle = 0;
        g_ext_crtc_id = dp_crtc_id;
        g_ext_conn_id = ext_conn->connector_id;
        g_ext_fd = fd;
        if (label_out && label_cap > 0) snprintf(label_out, (size_t)label_cap, "Off");
        drmModeFreeConnector(ext_conn);
        drmModeFreeResources(res);
        return 0;
    }

    if (ext_conn->count_modes == 0) {
        drmModeFreeConnector(ext_conn);
        drmModeFreeResources(res);
        return -EAGAIN;
    }

    uint32_t tw = 1920, th = 1080;
    unsigned int thz = 60;
    switch (preset) {
    case 1: tw = 1280; th = 720;  thz = 60; break;
    case 2: tw = 1920; th = 1080; thz = 60; break;
    case 3: tw = 2560; th = 1440; thz = 60; break;
    case 4: tw = 3840; th = 2160; thz = 60; break;
    default: tw = 1920; th = 1080; thz = 60; break;
    }

    int idx = find_best_mode(ext_conn, tw, th, thz, 0, 0);
    int rc = -ENOENT;
    if (idx >= 0) {
        rc = commit_ext_mode(fd, dp_crtc_id, ext_conn->connector_id,
                             &ext_conn->modes[idx], label_out, label_cap);
    }

    /* For 4K, retry @30Hz if @60Hz exceeds 2-lane HBR2 bandwidth. */
    if (rc < 0 && preset == 4) {
        int idx30 = find_best_mode(ext_conn, 3840, 2160, 30, 30, 1);
        if (idx30 >= 0) {
            rc = commit_ext_mode(fd, dp_crtc_id, ext_conn->connector_id,
                                 &ext_conn->modes[idx30], label_out, label_cap);
        }
    }

    /* Last-resort fallback to 1080p@60 if selected preset failed. */
    if (rc < 0 && preset != 2) {
        int idx1080 = find_best_mode(ext_conn, 1920, 1080, 60, 60, 1);
        if (idx1080 >= 0) {
            rc = commit_ext_mode(fd, dp_crtc_id, ext_conn->connector_id,
                                 &ext_conn->modes[idx1080], label_out, label_cap);
        }
    }

    drmModeFreeConnector(ext_conn);
    drmModeFreeResources(res);
    return rc;
}
