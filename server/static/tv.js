'use strict';
// The TV page: every camera as a run of still pictures. Pressing one fills
// the screen with it, and pressing again goes back.
//
// Written in old-style JavaScript on purpose (no arrow functions, fetch or
// promises), because TV browsers are often years behind.
(function () {
  var box = document.getElementById('tiles');
  var note = document.getElementById('note');
  var tiles = [];
  var big = null;

  function getJson(url, done) {
    var x = new XMLHttpRequest();
    x.open('GET', url);
    x.timeout = 15000;
    x.onload = function () {
      if (x.status === 401) { location.href = '/login?tv'; return; }
      var data = null;
      try { data = JSON.parse(x.responseText); } catch (e) { /* not ours */ }
      done(x.status === 200 ? data : null);
    };
    x.onerror = x.ontimeout = function () { done(null); };
    x.send();
  }

  function el(tag, cls, parent) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    parent.appendChild(e);
    return e;
  }

  function two(n) { return (n < 10 ? '0' : '') + n; }
  function clock(ms) {
    var d = new Date(ms);
    return two(d.getHours()) + ':' + two(d.getMinutes());
  }

  function Tile(cam) {
    var self = this;
    this.id = cam.id;
    this.on = cam.enabled;
    this.seen = 0;       // when the last picture came
    this.asked = 0;      // when the one being waited for was asked for (0: none)
    this.root = el('div', 'tile', box);
    this.root.tabIndex = 0;
    // Two pictures, so the next one loads out of sight and then takes over.
    this.shown = this.picture();
    this.next = this.picture();
    this.name = el('div', 'name', this.root);
    this.name.appendChild(document.createTextNode(cam.name));
    this.msg = el('span', '', el('div', 'msg', this.root));
    this.root.onclick = function () { big = big === self ? null : self; layout(); };
    this.root.onkeydown = function (e) { if (e.keyCode === 13) self.root.onclick(); };
  }

  Tile.prototype.picture = function () {
    var self = this;
    var img = el('img', '', this.root);
    img.alt = '';
    img.style.visibility = 'hidden';
    img.onload = function () {
      self.asked = 0;
      self.seen = Date.now();
      self.next = self.shown;
      self.shown = img;
      self.fit(img);
      img.style.visibility = 'visible';
      self.next.style.visibility = 'hidden';
      self.say();
      self.ask();
    };
    img.onerror = function () {
      self.asked = 0;
      self.say();
      setTimeout(function () { self.ask(); }, 2000);
    };
    return img;
  };

  // The Pi answers once the camera has a new picture, so asking again after
  // each one keeps pace with it.
  Tile.prototype.ask = function () {
    if (this.asked || !this.on || document.hidden || (big && big !== this)) return;
    this.asked = Date.now();
    this.next.src = '/api/cameras/' + encodeURIComponent(this.id) + '/picture?t=' + this.asked;
  };

  // As large as it goes without cropping or stretching.
  Tile.prototype.fit = function (img) {
    var w = this.root.clientWidth, h = this.root.clientHeight;
    if (!img.naturalWidth || !w) return;
    var k = Math.min(w / img.naturalWidth, h / img.naturalHeight);
    var iw = Math.round(img.naturalWidth * k), ih = Math.round(img.naturalHeight * k);
    img.style.width = iw + 'px';
    img.style.height = ih + 'px';
    img.style.left = Math.round((w - iw) / 2) + 'px';
    img.style.top = Math.round((h - ih) / 2) + 'px';
  };

  // Says so when the picture is old, so a frozen one isn't taken for live.
  Tile.prototype.say = function () {
    var old = Date.now() - this.seen > 15000;
    var text = '';
    if (!this.on) text = 'Recording is off';
    else if (!this.seen) text = 'Waiting for a picture…';
    else if (old) text = 'No new picture since ' + clock(this.seen);
    if (this.msg.textContent !== text) this.msg.textContent = text;
    this.msg.style.display = text ? '' : 'none';
  };

  function layout() {
    var n = big ? 1 : tiles.length;
    var cols = Math.ceil(Math.sqrt(n)) || 1;
    var rows = Math.ceil(n / cols) || 1;
    var i, t, at = 0;
    for (i = 0; i < tiles.length; i++) {
      t = tiles[i];
      if (big && big !== t) { t.root.style.display = 'none'; continue; }
      t.root.style.display = '';
      t.root.style.width = 100 / cols + '%';
      t.root.style.height = 100 / rows + '%';
      t.root.style.left = (at % cols) * 100 / cols + '%';
      t.root.style.top = Math.floor(at / cols) * 100 / rows + '%';
      t.fit(t.shown);
      t.ask();
      at++;
    }
  }

  function update(cams) {
    var i, same = !!cams && cams.length === tiles.length;
    if (!cams) {
      if (!tiles.length) note.textContent = "Can't reach the recorder. Trying again…";
      return;
    }
    for (i = 0; same && i < cams.length; i++) same = cams[i].id === tiles[i].id;
    if (!same) {
      box.innerHTML = '';
      big = null;
      tiles = [];
      for (i = 0; i < cams.length; i++) tiles.push(new Tile(cams[i]));
      layout();
    }
    for (i = 0; i < cams.length; i++) {
      tiles[i].on = cams[i].enabled;
      tiles[i].say();
      tiles[i].ask();
    }
    note.textContent = cams.length ? '' : 'No cameras are set up yet.';
  }

  function refresh() { if (!document.hidden) getJson('/api/cameras', update); }

  // Checks for a picture that never came (a TV can drop a request without a
  // word), and for old pictures.
  function check() {
    for (var i = 0; i < tiles.length; i++) {
      var t = tiles[i];
      if (t.asked && Date.now() - t.asked > 20000) t.asked = 0;
      t.say();
      t.ask();
    }
  }

  document.getElementById('logout').onclick = function () {
    getJson('/api/session', function (s) {
      if (!s) return;
      var x = new XMLHttpRequest();
      x.open('POST', '/logout');
      x.setRequestHeader('X-CSRF-Token', s.csrfToken);
      x.onload = function () { location.href = '/login?tv'; };
      x.send();
    });
  };
  window.onresize = layout;
  document.addEventListener('visibilitychange', function () { refresh(); check(); });
  setInterval(refresh, 20000);
  setInterval(check, 5000);
  refresh();
})();
