'use strict';
// Shows why the last sign-in didn't work, from the ?error / ?locked the server adds.
(() => {
  const q = new URLSearchParams(location.search);
  const msg = document.getElementById('login-msg');
  if (q.has('locked')) {
    msg.textContent = 'Too many failed attempts from this device. Try again in a few minutes.';
  } else if (q.has('error')) {
    msg.textContent = 'Wrong username or password.';
  } else {
    return;
  }
  msg.hidden = false;
})();
