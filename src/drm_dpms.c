#include <dirent.h>
#include <drm_mode.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

static int g_fd = -1;
static uint32_t g_conn_id = 0;
static uint32_t g_dpms_prop_id = 0;

static int try_set_on_fd(int fd, uint64_t mode) {
    drmModeRes *res = drmModeGetResources(fd);
    if (!res) return -2;
    int rc = -3;
    for (int i = 0; i < res->count_connectors; i++) {
        drmModeConnector *conn = drmModeGetConnector(fd, res->connectors[i]);
        if (!conn) continue;
        if (conn->connection == DRM_MODE_CONNECTED) {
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
        }
        drmModeFreeConnector(conn);
        if (rc == 0) break;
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

    int is_auto = (card_path == NULL || card_path[0] == '\0' || strcmp(card_path, "auto") == 0);

    DIR *d = opendir("/proc/self/fd");
    if (!d) return -1;
    struct dirent *ent;
    char linkpath[128], target[256];
    int last_rc = -4;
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
            int rc = try_set_on_fd(fd, mode);
            if (rc == 0) {
                closedir(d);
                return 0;
            }
            last_rc = rc;
        }
    }
    closedir(d);
    return last_rc;
}
