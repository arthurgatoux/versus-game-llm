// Navigation clavier du plateau et saisie d'un coup en deux cases.
(() => {
  let focused = null; // case à retrouver après un rafraîchissement
  let from = null;

  const cells = (board) => [...board.querySelectorAll("[role=gridcell]")];
  const choices = () => [...document.querySelectorAll(".moves [data-from]")];

  function refresh() {
    const board = document.querySelector(".board");
    if (!board) return;
    const all = cells(board);
    const index = focused ?? 0;
    all.forEach((c, i) => (c.tabIndex = i === index ? 0 : -1));
    from = null;
    scrollToLatest();
    const status = document.getElementById("announce");
    if (status && status.textContent !== board.dataset.announce) status.textContent = board.dataset.announce;
  }

  // Les listes remplacées par htmx reviennent en haut : on montre le coup courant.
  function scrollToLatest() {
    const history = document.querySelector(".history");
    const current = history?.querySelector("[aria-current]");
    if (current) history.scrollTop = current.parentElement.offsetTop - history.offsetTop - history.clientHeight / 2;
  }

  function scrollChat() {
    for (const panel of document.querySelectorAll(".panel")) panel.scrollTop = panel.scrollHeight;
  }

  function mark(square) {
    from = square;
    const targets = new Set(choices().filter((b) => b.dataset.from === square).map((b) => b.dataset.to));
    for (const c of cells(document.querySelector(".board"))) {
      c.classList.toggle("selected", c.dataset.sq === square);
      c.classList.toggle("target", targets.has(c.dataset.sq));
    }
    for (const b of choices()) b.hidden = square !== null && b.dataset.from !== square;
  }

  document.addEventListener("keydown", (event) => {
    const cell = event.target.closest?.(".board [role=gridcell]");
    if (!cell) return;
    if (event.key === "Escape") return mark(null);
    const board = cell.closest(".board");
    const size = board.querySelector("[role=row]").children.length;
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -size, ArrowDown: size }[event.key];
    if (!step) return;
    event.preventDefault();
    const all = cells(board);
    const i = all.indexOf(cell);
    const next = i + step;
    const sameRow = Math.abs(step) !== 1 || Math.floor(next / size) === Math.floor(i / size);
    if (all[next] && sameRow) all[next].focus();
  });

  document.addEventListener("focusin", (event) => {
    const cell = event.target.closest?.(".board [role=gridcell]");
    if (!cell) return;
    const all = cells(cell.closest(".board"));
    focused = all.indexOf(cell);
    all.forEach((c) => (c.tabIndex = c === cell ? 0 : -1));
  });

  document.addEventListener("click", (event) => {
    const cell = event.target.closest?.(".board [role=gridcell]");
    if (!cell || !choices().length) return;
    const square = cell.dataset.sq;
    const matches = choices().filter((b) => b.dataset.from === from && b.dataset.to === square);
    if (matches.length === 1) return matches[0].click();
    if (matches.length > 1) {
      // Promotion ou rafles différentes : l'utilisateur choisit parmi ces coups.
      for (const b of choices()) b.hidden = !matches.includes(b);
      return matches[0].focus();
    }
    mark(choices().some((b) => b.dataset.from === square) ? square : null);
  });

  document.addEventListener("htmx:afterSwap", (event) => {
    if (event.target.id === "chat-live") return scrollChat();
    if (event.target.id !== "board-live") return;
    const hadFocus = document.activeElement === document.body;
    refresh();
    if (hadFocus && focused !== null) cells(event.target.querySelector(".board"))[focused]?.focus();
  });

  document.addEventListener("change", (event) => event.target.name === "tab" && scrollChat());

  refresh();
  scrollChat();
})();
