/* External demo script for tests/pages/js.html (plain classic script, ES2020). */
(function () {
  'use strict';

  console.log('app.js loaded');

  var status = document.getElementById('status-card');
  var statusText = document.getElementById('status-text');
  var appOutput = document.getElementById('app-output');
  var actionButton = document.getElementById('action-btn');
  var actionResult = document.getElementById('action-result');
  var eventLog = document.getElementById('event-log');

  // Status card: classList hook (the .status rule paints #ff8800) plus an inline style.
  if (status && statusText) {
    status.classList.add('status');
    statusText.textContent = 'script running';
    status.style.borderLeft = '6px solid #123456';
  }

  // Build the "created by app.js" block with createElement / appendChild / innerHTML.
  if (appOutput) {
    appOutput.textContent = '';

    var heading = document.createElement('p');
    heading.id = 'app-heading';
    heading.textContent = 'Created by assets/app.js';
    appOutput.appendChild(heading);

    var tags = document.createElement('div');
    tags.className = 'tag-row';
    var names = ['createElement', 'classList', 'style', 'addEventListener'];
    for (var i = 0; i < names.length; i++) {
      var tag = document.createElement('span');
      tag.className = 'tag';
      tag.setAttribute('data-index', String(i));
      tag.textContent = names[i];
      tags.appendChild(tag);
    }
    appOutput.appendChild(tags);

    var note = document.createElement('div');
    note.id = 'app-html-note';
    note.innerHTML = '<em>innerHTML</em> note: <strong>parsed markup</strong>';
    appOutput.appendChild(note);
  }

  // localStorage: write, overwrite and read back.
  localStorage.setItem('demo.theme', 'light');
  localStorage.setItem('demo.visits', '1');
  var theme = localStorage.getItem('demo.theme');
  console.log('stored theme=' + theme);

  // Event listener: a click mutates the DOM and paints the result green.
  if (actionButton) {
    actionButton.addEventListener('click', function (event) {
      if (actionResult) {
        actionResult.textContent = (event && event.type === 'click') ? 'button clicked' : 'action fired';
        actionResult.style.backgroundColor = '#00ff00';
      }
      if (status) {
        status.classList.add('status');
      }
      if (eventLog) {
        var li = document.createElement('li');
        li.textContent = 'click handled';
        eventLog.appendChild(li);
      }
    });
  }

  // fetch() the JSON asset: the Promise chain resolves before layout and paint.
  fetch('assets/data.json')
    .then(function (response) {
      console.log('fetch status=' + response.status + ' ok=' + response.ok);
      return response.json();
    })
    .then(function (data) {
      var fetchOutput = document.getElementById('fetch-output');
      if (fetchOutput) {
        fetchOutput.textContent = '';
        var line = document.createElement('p');
        line.id = 'fetch-greeting';
        line.textContent = data.greeting + ' (count=' + data.count + ')';
        line.style.color = '#0f766e';
        fetchOutput.appendChild(line);
      }
      console.log('fetch greeting=' + data.greeting);
    })
    .catch(function (err) {
      console.error('fetch failed: ' + err);
    });

  // A zero-delay timer runs right after the load events.
  setTimeout(function () {
    var output = document.getElementById('output');
    if (output) {
      var marker = document.createElement('p');
      marker.id = 'timer-marker';
      marker.textContent = 'timer marker from setTimeout 0';
      output.appendChild(marker);
    }
    console.log('timer 0 fired');
  }, 0);
})();
