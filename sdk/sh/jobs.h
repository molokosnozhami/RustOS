#pragma once
typedef struct {
    int id, pid[NSTAGE], n, code, stopped;
    char name[72];
} Job;
// The page heap is shared with the editable line. Layout, low to high:
// [line pages][active Job ... ->   free gap   <- ... Done]. The two
// vectors share pages: retiring a Job never needs a fresh allocation.
typedef struct {
    int id, code;
} Done;
enum { PAGE_BYTES = 4096 };
static char *line;
static int allocated;
static Job *jobs;
static size_t njobs, ndone, job_bytes;

static Done *results(void) {
    return (Done *)((char *)jobs + job_bytes) - ndone;
}

// Called only by the input editor, when no Job pointer is in use.
static int reserve(int n) {
    if (n > LINE_CAP)
        return 0;
    while (n >= allocated) {
        int64_t p = pages(1);
        if (p < 0)
            return 0;
        if (!allocated)
            line = (char *)p;
        char *base = line + allocated;
        for (size_t i = job_bytes; i; i--)
            base[i - 1 + PAGE_BYTES] = base[i - 1];
        allocated += PAGE_BYTES;
        if (job_bytes)
            jobs = (Job *)(line + allocated);
    }
    return 1;
}

static size_t occupied(void) { return njobs * sizeof(Job) + ndone * sizeof(Done); }

static Job *newjob(void) {
    if (job_bytes - occupied() < sizeof(Job)) {
        int64_t p = pages(1);
        if (p < 0)
            return 0;
        if (!job_bytes)
            jobs = (Job *)p;
        Done *old = results();
        job_bytes += PAGE_BYTES;
        Done *dest = results();
        for (size_t i = ndone; i; i--)
            dest[i - 1] = old[i - 1];
    }
    Job *j = &jobs[njobs++];
    *j = (Job){0};
    return j;
}

static void trim_jobs(void) {
    size_t unused = (job_bytes - occupied()) / PAGE_BYTES;
    if (!unused)
        return;
    Done *old = results();
    job_bytes -= unused * PAGE_BYTES;
    Done *dest = results();
    for (size_t i = 0; i < ndone; i++)
        dest[i] = old[i];
    // Shrinking valid top pages is allocation-free.
    pages(-(int64_t)unused);
    if (!job_bytes)
        jobs = 0;
}

// Never keep a pointer to a slot across removal or a line resize.
static void remove_job(Job *j) {
    njobs--;
    for (; j < jobs + njobs; j++)
        *j = j[1];
}
static int describe(const Job *j, const char *label) {
    char msg[110] = "[";
    decimal(msg + 1, j->id);
    join(msg, sizeof msg, msg, "] ");
    join(msg, sizeof msg, msg, label);
    join(msg, sizeof msg, msg, " ");
    join(msg, sizeof msg, msg, j->name);
    join(msg, sizeof msg, msg, "\n");
    return write_all(1, msg, len(msg));
}

// The last slot belongs to the pipeline being assembled, not to the
// snapshot. Job has no pointers. Copy only live records, not the history.
static int seed_jobs(int child) {
    size_t bytes = (njobs - 1) * sizeof(Job);
    for (size_t off = 0; off < bytes; off += PAGE_BYTES) {
        size_t n = bytes - off;
        int64_t rc = call(SYS_SEED, child, (uintptr_t)jobs + off,
                          n < PAGE_BYTES ? n : PAGE_BYTES, 0, 0);
        if (rc < 0)
            return rc;
    }
    return 0;
}
static int print_snapshot(void) {
    int64_t base = call(SYS_SEED, 0, 0, 0, 0, 0);
    int64_t end = pages(0);
    if (base < 0 || end < base)
        return fail("jobs: snapshot unavailable\n");
    const Job *list = (const Job *)base;
    size_t count = (end - base) / sizeof(Job);
    for (size_t i = 0; i < count && list[i].id; i++)
        if (describe(&list[i], list[i].stopped ? "Stopped" : "Running") < 0)
            return 141;
    return 0;
}
static int collect(Job *j, int block) {
    int alive = 0;
    j->stopped = 0;
    for (int i = 0; i < j->n; i++) {
        if (!j->pid[i])
            continue;
        int r = observe(j->pid[i], block);
        if (r >= 256) {
            if (r == 257)
                j->stopped = 1;
            alive = 1;
        } else {
            if (i == j->n - 1)
                j->code = r < 0 ? 127 : r;
            j->pid[i] = 0;
        }
    }
    return alive;
}
// Collect each child exactly once. An asynchronous notice is not a wait.
static void poll_jobs(int notify) {
    if (notify && (!njobs || observe(0, 0) == 0))
        return;
    // Partition in one pass. A burst of exits must not shift the entire
    // list once per exit. Keep live jobs in their original order.
    size_t keep = 0;
    for (size_t i = 0; i < njobs; i++) {
        Job *j = &jobs[i];
        if (collect(j, 0)) {
            if (!notify)
                describe(j, j->stopped ? "Stopped" : "Running");
            if (i != keep) {
                Job retired = jobs[keep];
                jobs[keep] = *j;
                *j = retired;
            }
            keep++;
            continue;
        }
        if (notify) {
            char msg[16] = "Done(";
            int n = decimal(msg + 5, j->code);
            msg[5 + n] = ')';
            msg[6 + n] = 0;
            print("\r\033[K");
            describe(j, msg);
        } else {
            describe(j, "Done");
        }
    }
    // Pack from the end so a result cannot overwrite a pending record.
    while (njobs > keep) {
        Job *j = &jobs[--njobs];
        Done result = {j->id, j->code};
        ndone++;
        results()[0] = result;
    }
    trim_jobs();
}
static int finish(Job *j, int fg) {
    int alive = collect(j, 1);
    if (fg)
        group(j->id, 0);
    if (alive) {
        if (fg)
            lastpid = j->id;
        describe(j, "Stopped");
        return 148;
    }
    int code = j->code;
    remove_job(j);
    trim_jobs();
    return code;
}
static int wait_all(void) {
    int rc = 0;
    size_t keep = 0;
    for (size_t i = 0; i < njobs; i++) {
        Job *j = &jobs[i];
        if (collect(j, 1)) {
            describe(j, "Stopped");
            jobs[keep++] = *j;
            rc = 148;
        } else
            rc = j->code;
    }
    njobs = keep;
    ndone = 0;
    trim_jobs();
    return rc;
}
static int manage(int n, char **v) {
    if (eq(v[0], "jobs")) {
        poll_jobs(0);
        return 0;
    }
    if (eq(v[0], "wait") && n == 1)
        return wait_all();
    int id = n > 1 ? integer(v[n - 1] + (v[n - 1][0] == '%')) : lastpid;
    Job *j = 0;
    for (size_t i = 0; i < njobs; i++)
        if (id > 0 && jobs[i].id == id) {
            j = &jobs[i];
            break;
        }
    if (!j && id > 0 && eq(v[0], "wait") && ndone) {
        Done *done = results();
        for (size_t i = 0; i < ndone; i++)
            if (done[i].id == id) {
                int code = done[i].code;
                done[i] = done[0];
                ndone--;
                trim_jobs();
                return code;
            }
    }
    if (!j)
        return fail("no such job\n");
    if (eq(v[0], "wait"))
        return finish(j, 0);
    int op = eq(v[0], "fg") ? 1 : eq(v[0], "bg") || eq(v[0], "cont") ? 2 : eq(v[0], "stop") ? 3 : 6;
    if (n == 3 && eq(v[0], "kill")) {
        if (eq(v[1], "-STOP"))
            op = 3;
        else if (eq(v[1], "-CONT"))
            op = 2;
        else if (eq(v[1], "-9"))
            op = 4;
        else if (!eq(v[1], "-TERM"))
            return fail("unknown signal\n");
    }
    if (group(id, op) < 0)
        return fail("job already finished\n");
    j->stopped = op == 3;
    if (op == 1)
        return finish(j, 1);
    if (op == 2 || op == 3)
        describe(j, op == 2 ? "Running" : "Stopped");
    return 0;
}
static void cancel(Job *j) {
    if (j->id) {
        group(j->id, 4);
        collect(j, 0);
    }
    remove_job(j);
    trim_jobs();
}
