'use strict';
// Shows why the last sign-in didn't work, from what the server adds to the
// address. Old-style JavaScript, because the TV's sign-in page uses it too.
(function () {
  var why = '&' + location.search.slice(1) + '&';
  var msg = document.getElementById('login-msg');
  if (why.indexOf('&locked&') >= 0) {
    msg.textContent = 'Too many failed attempts from this device. Try again in a few minutes.';
  } else if (why.indexOf('&error&') >= 0) {
    msg.textContent = 'Wrong username or password.';
  } else if (why.indexOf('&elsewhere&') >= 0) {
    msg.textContent = "This browser didn't say that the form came from this page, so it wasn't accepted. Try again, or use another browser.";
  } else {
    return;
  }
  msg.hidden = false;
})();
