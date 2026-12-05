// Plateau : navigation clavier, saisie d'un coup en deux cases, déplacement animé.
(() => {
  const GLIDE = "cubic-bezier(.22,1,.36,1)";
  const calm = matchMedia("(prefers-reduced-motion: reduce)");

  let focused = null; // case à retrouver après un rafraîchissement
  let from = null;
  let before = null; // plateau juste avant son remplacement
  let focusKey = null; // lien de replay à retrouver
  let seenBubbles = null;
  let flights = [];
  const reading = new Map(); // panneau de discussion remonté -> position de lecture

  const cells = (board) => [...board.querySelectorAll("[role=gridcell]")];
  const choices = () => [...document.querySelectorAll(".moves [data-from]")];
  const square = (board, name) => board.querySelector(`[data-sq="${CSS.escape(name)}"]`);

  function refresh() {
    const board = document.querySelector(".board");
    if (!board) return;
    const index = focused ?? 0;
    cells(board).forEach((c, i) => {
      c.tabIndex = i === index ? 0 : -1;
      c.classList.toggle("movable", choices().some((b) => b.dataset.from === c.dataset.sq));
    });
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

  const panelKey = (panel) => (panel.classList.contains("panel-chat") ? "chat" : "thoughts");

  // Suit le dernier message, sauf si le lecteur est remonté : il garde alors sa place.
  function scrollChat() {
    for (const panel of document.querySelectorAll(".panel")) panel.scrollTop = reading.get(panelKey(panel)) ?? panel.scrollHeight;
  }

  // Apparition douce, sans déborder vers le bas : cela fausserait la détection du suivi.
  function welcomeBubbles() {
    const bubbles = [...document.querySelectorAll(".bubble")];
    const keys = bubbles.map((b) => b.closest(".panel").className + b.textContent);
    if (seenBubbles && !calm.matches) {
      bubbles.forEach((b, i) => {
        if (!seenBubbles.has(keys[i])) {
          b.animate([{ opacity: 0, transform: "scale(.96)" }, { opacity: 1, transform: "none" }], { duration: 320, easing: GLIDE });
        }
      });
    }
    seenBubbles = new Set(keys);
  }

  function snapshot(board) {
    const pieces = new Map();
    for (const cell of cells(board)) {
      const piece = cell.querySelector("[data-piece]");
      if (piece) pieces.set(cell.dataset.sq, { code: piece.dataset.piece, node: piece.cloneNode(true) });
    }
    return { game: board.dataset.game, ply: Number(board.dataset.ply), last: board.dataset.last, pieces };
  }

  function land() {
    for (const done of flights.splice(0)) done();
  }

  // Une copie de la pièce vole au-dessus du plateau : les cases rognent leur contenu.
  function ghost(node, rect) {
    const copy = node.cloneNode(true);
    copy.classList.add("ghost");
    copy.setAttribute("aria-hidden", "true");
    Object.assign(copy.style, { left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px` });
    document.body.append(copy);
    return copy;
  }

  // Rectangle qu'occupe (ou occuperait) une pièce au centre d'une case.
  function spot(cell, isDisc) {
    const box = cell.getBoundingClientRect();
    const size = box.width * (isDisc ? 0.78 : 0.9);
    return { left: box.left + (box.width - size) / 2, top: box.top + (box.height - size) / 2, width: size, height: size };
  }

  function glide(board, path, node, arrival) {
    const isDisc = node.classList.contains("disc");
    const stops = path.map((name) => spot(square(board, name), isDisc));
    const end = stops.at(-1);
    const copy = ghost(node, end);
    copy.style.zIndex = "51"; // au-dessus des pièces qu'elle enjambe
    if (arrival) arrival.style.visibility = "hidden";
    const frames = stops.map((s) => ({ transform: `translate(${s.left - end.left}px, ${s.top - end.top}px)` }));
    // Léger soulèvement à mi-course d'un trajet simple.
    if (frames.length === 2) {
      const [a, b] = [stops[0], stops[1]];
      frames.splice(1, 0, { transform: `translate(${(a.left - b.left) / 2}px, ${(a.top - b.top) / 2}px) scale(1.12)` });
    }
    const duration = path.length > 2 ? 220 * (path.length - 1) : 300;
    const animation = copy.animate(frames, { duration, easing: path.length > 2 ? "ease-in-out" : GLIDE, fill: "both" });
    const done = () => {
      copy.remove();
      if (arrival) arrival.style.visibility = "";
    };
    flights.push(done);
    animation.finished.then(done, done);
    return duration;
  }

  function vanish(board, name, node, delay) {
    const copy = ghost(node, spot(square(board, name), node.classList.contains("disc")));
    const animation = copy.animate([{ opacity: 1, transform: "scale(1)" }, { opacity: 0, transform: "scale(.4)" }], { duration: 260, delay, easing: "ease-in", fill: "both" });
    const done = () => copy.remove();
    flights.push(done);
    animation.finished.then(done, done);
  }

  function animateMove(old, board) {
    if (calm.matches || !old || old.game !== board.dataset.game) return;
    const step = Number(board.dataset.ply) - old.ply;
    if (Math.abs(step) !== 1) return; // saut ou simple rafraîchissement
    const move = step === 1 ? board.dataset.last : old.last;
    if (!move) return;
    const isDraughts = board.dataset.size === "10";
    const path = isDraughts ? move.split(/[-x]/) : [move.slice(0, 2), move.slice(2, 4)];
    if (step === -1) path.reverse();

    const now = new Map(cells(board).flatMap((c) => {
      const piece = c.querySelector("[data-piece]");
      return piece ? [[c.dataset.sq, piece]] : [];
    }));
    const [start, end] = [path[0], path.at(-1)];
    const mover = old.pieces.get(start);
    if (!mover || !now.has(end)) return;
    const duration = glide(board, path, mover.node, now.get(end));

    const lost = [...old.pieces].filter(([name, p]) => name !== start && now.get(name)?.dataset.piece !== p.code);
    const gained = [...now].filter(([name, p]) => name !== end && old.pieces.get(name)?.code !== p.dataset.piece);
    for (const [name, piece] of gained) {
      // La tour du roque : même pièce disparue d'une case, apparue sur une autre.
      const source = lost.findIndex(([, p]) => p.code === piece.dataset.piece);
      if (source >= 0 && !isDraughts && mover.code.endsWith("K")) {
        const [[origin, p]] = lost.splice(source, 1);
        glide(board, [origin, name], p.node, piece);
      } else {
        piece.animate([{ opacity: 0, transform: "scale(.4)" }, { opacity: 1, transform: "none" }], { duration: 260, delay: duration / 2, easing: GLIDE, fill: "backwards" });
      }
    }
    for (const [name, p] of lost) vanish(board, name, p.node, duration * 0.6);
  }

  function mark(name) {
    from = name;
    const targets = new Set(choices().filter((b) => b.dataset.from === name).map((b) => b.dataset.to));
    for (const c of cells(document.querySelector(".board"))) {
      c.classList.toggle("selected", c.dataset.sq === name);
      c.classList.toggle("target", targets.has(c.dataset.sq));
    }
    for (const b of choices()) b.hidden = name !== null && b.dataset.from !== name;
  }

  document.addEventListener("keydown", (event) => {
    const cell = event.target.closest?.(".board [role=gridcell]");
    if (!cell) return;
    if (event.key === "Escape") return mark(null);
    const board = cell.closest(".board");
    const size = Number(board.dataset.size);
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
    const name = cell.dataset.sq;
    const matches = choices().filter((b) => b.dataset.from === from && b.dataset.to === name);
    if (matches.length === 1) return matches[0].click();
    if (matches.length > 1) {
      // Promotion ou rafles différentes : l'utilisateur choisit parmi ces coups.
      for (const b of choices()) b.hidden = !matches.includes(b);
      return matches[0].focus();
    }
    mark(choices().some((b) => b.dataset.from === name) ? name : null);
  });

  document.addEventListener("htmx:beforeSwap", (event) => {
    if (event.detail.target.id !== "board-live") return;
    land();
    const board = event.detail.target.querySelector(".board");
    before = board && snapshot(board);
    focusKey = document.activeElement?.dataset?.key ?? null;
  });

  document.addEventListener("htmx:afterSwap", (event) => {
    if (event.target.id === "chat-live") {
      scrollChat();
      return welcomeBubbles();
    }
    if (event.target.id !== "board-live") return;
    const lostFocus = document.activeElement === document.body;
    refresh();
    const board = event.target.querySelector(".board");
    if (lostFocus && focusKey) document.querySelector(`[data-key="${focusKey}"]`)?.focus({ preventScroll: true });
    else if (lostFocus && focused !== null) cells(board)[focused]?.focus({ preventScroll: true });
    animateMove(before, board);
    before = null;
  });

  // En replay, le chat arrive hors bande, sans évènement sur son ancien nœud.
  document.addEventListener("htmx:oobAfterSwap", () => {
    scrollChat();
    welcomeBubbles();
  });

  // « scroll » ne remonte pas dans le DOM : écoute en phase de capture.
  document.addEventListener("scroll", (event) => {
    const panel = event.target;
    if (!panel.classList?.contains("panel")) return;
    if (panel.scrollHeight - panel.scrollTop - panel.clientHeight < 4) reading.delete(panelKey(panel));
    else reading.set(panelKey(panel), panel.scrollTop);
  }, true);

  document.addEventListener("change", (event) => event.target.name === "tab" && scrollChat());

  for (const link of document.querySelectorAll("header nav a")) {
    if (link.pathname === location.pathname) link.setAttribute("aria-current", "page");
  }
  refresh();
  scrollChat();
  welcomeBubbles();
})();
