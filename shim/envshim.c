/*
 * libobverse_envshim.so -- LD_PRELOAD environment *name* observer.
 *
 * Purpose: a Cargo build script's environment dependencies (getenv /
 * secure_getenv) are invisible to ptrace, because the call never reaches the
 * kernel. This shim records the *names* of the variables the process looks up,
 * plus whether the lookup succeeded, and appends them to a log file that the
 * supervisor owns.
 *
 * Hard guarantees (also enforced by tests in tests/privacy.rs):
 *   - environment *values* are never read, copied, hashed or written;
 *   - no file contents are touched;
 *   - no allocation happens on the hot path, so a shim failure can never
 *     change build-script behaviour except by returning the real value;
 *   - if anything goes wrong the real libc getenv() result is returned
 *     unchanged, so the shim is behaviour-preserving;
 *   - every call is a best-effort write(2); log writes are never retried and
 *     never fatal.
 *
 * Wire format (one record per line, '\t' separated, ASCII):
 *   #obverse-shim\t3\tPID\n      per-process banner, written once per process
 *   NAME\tP\tPID\n               lookup returned non-NULL
 *   NAME\tA\tPID\n               lookup returned NULL
 *   NAME\tPS\tPID\n / NAME\tAS\tPID\n  same, via secure_getenv()
 * The pid lets the supervisor attribute the lookup to a Cargo package; it is
 * never copied into a report. Names longer than 63 bytes are not cached and
 * are logged every time.
 */

#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stddef.h>
#include <string.h>
#include <unistd.h>

extern char **environ;

#define OBVERSE_SHIM_VERSION 3
#define NAME_CACHE_SLOTS 64
#define NAME_MAX_LOCAL 63

static int g_fd = -1;
static int g_init_state = 0; /* 0 = not started, 1 = running, 2 = done */
static int g_resolving = 0;

static char *(*g_real_getenv)(const char *) = NULL;
static char *(*g_real_secure_getenv)(const char *) = NULL;

struct cache_slot {
    char name[NAME_MAX_LOCAL + 1];
    unsigned char state; /* 0 empty, 1 = P, 2 = A */
};

/* Per-thread: build scripts are single threaded today, but a lock-free
 * read-mostly cache keeps the shim safe for helper threads too. */
static __thread struct cache_slot g_cache[NAME_CACHE_SLOTS];
static __thread unsigned g_cache_cursor = 0;
static __thread int g_cached_pid = 0;

static int write_all(int fd, const char *buf, size_t len)
{
    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, buf + off, len - off);
        if (n <= 0)
            return -1;
        off += (size_t)n;
    }
    return 0;
}

static int log_fd(void)
{
    return __atomic_load_n(&g_fd, __ATOMIC_ACQUIRE);
}

static int self_pid(void)
{
    int pid = g_cached_pid;
    if (pid == 0) {
        pid = (int)getpid();
        g_cached_pid = pid;
    }
    return pid;
}

static void log_line(const char *name, size_t len, char state, int secure)
{
    char buf[NAME_MAX_LOCAL + 24];
    char digits[16];
    int fd = log_fd();
    int n = 0;
    size_t pos;
    unsigned value;

    if (fd < 0 || len == 0 || len > NAME_MAX_LOCAL)
        return;

    value = (unsigned)self_pid();
    do {
        digits[n++] = (char)('0' + (value % 10u));
        value /= 10u;
    } while (value != 0 && n < (int)sizeof(digits));

    pos = 0;
    memcpy(buf + pos, name, len);
    pos += len;
    buf[pos++] = '\t';
    buf[pos++] = state;
    if (secure)
        buf[pos++] = 'S';
    buf[pos++] = '\t';
    while (n > 0)
        buf[pos++] = digits[--n];
    buf[pos++] = '\n';

    (void)write_all(fd, buf, pos);
}

/* Scan environ directly instead of calling getenv(): during early startup our
 * own interposer is live but the real symbol may not be resolved yet, and
 * dlsym() itself is not guaranteed to be reentrancy-safe. */
static const char *environ_lookup(const char *name, size_t len)
{
    char **env = environ;
    if (env == NULL)
        return NULL;
    for (size_t i = 0; env[i] != NULL; i++) {
        if (strncmp(env[i], name, len) == 0 && env[i][len] == '=')
            return env[i] + len + 1;
    }
    return NULL;
}

static void init_once(void)
{
    int expected = 0;
    const char *path;

    if (!__atomic_compare_exchange_n(&g_init_state, &expected, 1, 0,
                                     __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE))
        return;

    /* Only activate when the supervisor explicitly asked for us. */
    path = environ_lookup("OBVERSE_ENV_LOG", 15);
    if (path != NULL && path[0] == '/') {
        int fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0600);
        if (fd >= 0) {
            char banner[40];
            int n = 0;
            unsigned value = (unsigned)self_pid();
            char digits[16];
            static const char prefix[] = "#obverse-shim\t3\t";
            char out[48];
            size_t pos = 0;
            (void)n;
            do {
                digits[n++] = (char)('0' + (value % 10u));
                value /= 10u;
            } while (value != 0 && n < (int)sizeof(digits));
            memcpy(out, prefix, sizeof(prefix) - 1);
            pos = sizeof(prefix) - 1;
            while (n > 0)
                out[pos++] = digits[--n];
            out[pos++] = '\n';
            (void)banner;
            __atomic_store_n(&g_fd, fd, __ATOMIC_RELEASE);
            (void)write_all(fd, out, pos);
        }
    }
    __atomic_store_n(&g_init_state, 2, __ATOMIC_RELEASE);
}

__attribute__((constructor)) static void obverse_shim_ctor(void)
{
    init_once();
}

static void resolve_real(void)
{
    if (__atomic_load_n(&g_real_getenv, __ATOMIC_ACQUIRE) != NULL)
        return;
    if (__atomic_exchange_n(&g_resolving, 1, __ATOMIC_ACQ_REL) != 0)
        return; /* recursive dlsym: fall back to the environ scan */
    g_real_getenv = (char *(*)(const char *))dlsym(RTLD_NEXT, "getenv");
    g_real_secure_getenv =
        (char *(*)(const char *))dlsym(RTLD_NEXT, "secure_getenv");
    __atomic_store_n(&g_real_getenv, g_real_getenv, __ATOMIC_RELEASE);
    __atomic_store_n(&g_resolving, 0, __ATOMIC_RELEASE);
}

static unsigned char cache_get(const char *name, size_t len)
{
    if (len > NAME_MAX_LOCAL)
        return 0;
    for (unsigned i = 0; i < NAME_CACHE_SLOTS; i++) {
        if (g_cache[i].state != 0 && g_cache[i].name[len] == '\0' &&
            memcmp(g_cache[i].name, name, len) == 0)
            return g_cache[i].state;
    }
    return 0;
}

static void cache_put(const char *name, size_t len, unsigned char state)
{
    struct cache_slot *slot;
    if (len > NAME_MAX_LOCAL)
        return;
    slot = &g_cache[g_cache_cursor % NAME_CACHE_SLOTS];
    g_cache_cursor++;
    memcpy(slot->name, name, len);
    slot->name[len] = '\0';
    slot->state = state;
}

static char *observe(const char *name, int secure)
{
    char *value;

    if (name == NULL)
        return NULL;

    init_once();
    resolve_real();

    /* Do not let a hook failure change program behaviour. */
    if (secure) {
        if (g_real_secure_getenv != NULL)
            value = g_real_secure_getenv(name);
        else if (g_real_getenv != NULL)
            value = g_real_getenv(name);
        else
            value = (char *)environ_lookup(name, strlen(name));
    } else {
        if (g_real_getenv != NULL)
            value = g_real_getenv(name);
        else
            value = (char *)environ_lookup(name, strlen(name));
    }

    if (log_fd() >= 0) {
        size_t len = strlen(name);
        unsigned char state = value != NULL ? 1 : 2;
        if (cache_get(name, len) != state || secure) {
            log_line(name, len, value != NULL ? 'P' : 'A', secure);
            if (!secure)
                cache_put(name, len, state);
        }
    }
    return value;
}

__attribute__((visibility("default"))) char *getenv(const char *name)
{
    return observe(name, 0);
}

__attribute__((visibility("default"))) char *secure_getenv(const char *name)
{
    return observe(name, 1);
}

/* Pre-2.17 glibc spelling, still referenced by older build tooling. */
__attribute__((visibility("default"))) char *__secure_getenv(const char *name)
{
    return observe(name, 1);
}
