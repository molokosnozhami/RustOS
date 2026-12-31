// Stable numeric IDs: removing an empty desk never renumbers shortcuts.
// Nodes share a page and return to the WM's free list on close.
static Workspace *workspace(int id, int create) {
    Workspace **slot = &spaces;
    while (*slot && (*slot)->id < id)
        slot = &(*slot)->next;
    if (*slot && (*slot)->id == id)
        return *slot;
    if (!create)
        return 0;
    if (!unused) {
        long mem = pages(1);
        if (mem < 0) {
            warn("Нет памяти для рабочего пространства");
            return 0;
        }
        Workspace *pool = (Workspace *)mem;
        for (size_t i = 0; i < 4096 / sizeof(*pool); i++) {
            pool[i].next = unused;
            unused = &pool[i];
        }
    }
    Workspace *w = unused;
    unused = w->next;
    *w = (Workspace){.next = *slot, .id = id, .split_pct = 38, .ratio_pct = 55};
    return *slot = w;
}
static void remember(void) {
    Workspace *w = workspace(desk, 0);
    w->selected = focus;
    w->split_pct = split;
    w->ratio_pct = ratio;
    w->horizontal = orientation;
    w->maximized = zoom != 0;
}
static void activate(Workspace *w) {
    desk = w->id;
    split = w->split_pct;
    ratio = w->ratio_pct;
    orientation = w->horizontal;
    zoom = 0;
    select_frame(w->selected ? w->selected : first_visible());
    if (w->maximized)
        zoom = focus;
    full = 1;
    print("workspace active=");
    number(desk + 1);
    print(" focus=");
    number(focus ? focus->id : 0);
    print("\n");
}
static void change_workspace(int target, int move) {
    if (desk == target)
        return;
    Workspace *w = workspace(target, 1);
    if (!w)
        return;
    cancel_pointer();
    remember();
    if (move && focus) {
        // The user stays with this client. Never hand a transient clipboard
        // grant to another window on either side of the move.
        focus->desk = target;
        Workspace *source = workspace(desk, 0);
        source->selected = first_visible();
        source->maximized = 0;
        w->selected = focus;
    }
    activate(w);
}
static int neighbor(int forward) {
    Workspace *prev = 0;
    for (Workspace *w = spaces; w; w = w->next) {
        if (w->id == desk && forward)
            return w->next ? w->next->id : spaces->id;
        if (w->id == desk && prev)
            return prev->id;
        prev = w;
    }
    return prev->id;
}
static void new_workspace(void) {
    int id = 0;
    for (Workspace *w = spaces; w && w->id == id; w = w->next)
        id++;
    change_workspace(id, 0);
}
static void close_workspace(void) {
    if (local(frames)) {
        warn("Сначала перенесите или закройте все окна");
        return;
    }
    if (!spaces->next) {
        warn("Нужно хотя бы одно пространство");
        return;
    }
    int old = desk;
    change_workspace(neighbor(1), 0);
    Workspace **p = &spaces;
    while ((*p)->id != old)
        p = &(*p)->next;
    Workspace *w = *p;
    *p = w->next;
    w->next = unused;
    unused = w;
}
