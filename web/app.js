'use strict';
const $ = id => document.getElementById(id);
const token = location.hash.slice(1) || sessionStorage.getItem('access');
if (token) sessionStorage.setItem('access', token);
history.replaceState(null, '', '/');
let selected = '', project, current, refreshing = false;

function notice(text = '') {
  $('alert').textContent = text;
  $('alert').hidden = !text;
}
async function post(path, body = {}) {
  const res = await fetch(path, {method: 'POST', headers: {
    Authorization: 'Bearer ' + token, 'Content-Type': 'application/json'
  }, body: JSON.stringify(body)});
  if (!res.ok) throw Error('Connection failed. Check your local access link and the node status.');
  return res.json();
}
async function call(req, node = selected) {
  const answer = await post('/node/' + node, req);
  if (!answer.ok) throw Error(answer.error);
  if (node !== selected) throw Error('Node selection changed');
  return answer.data;
}
function action(button, fn) {
  button.onclick = async () => {
    button.disabled = true;
    notice();
    try { await fn(); } catch (e) { notice(e.message); }
    finally { button.disabled = false; }
  };
}
function element(tag, text) {
  const e = document.createElement(tag);
  e.textContent = text;
  return e;
}
function button(text, fn) {
  const b = element('button', text);
  action(b, fn);
  return b;
}
function row(parent, ...elements) {
  const r = element('div', '');
  r.className = 'row';
  r.append(...elements);
  parent.append(r);
}
const states = {running:'Running', succeeded:'Completed', cancelled:'Stopped', failed:'Failed', unknown:'Unknown'};
const when = n => new Date(n * 1000).toLocaleString('en-GB', {hour12:false});
async function refresh() {
  if (!selected || refreshing) return;
  refreshing = true;
  try {
    const {online} = await call({action:'seen'});
    $('online').textContent = online ? '● Online' : '○ Offline';
    $('online').classList.toggle('ok',online);
    if (!online) return;
    const data = await call({action:'status'});
    current = data.runs.find(r => r.state === 'running');
    $('busy').textContent = current ? 'Running' : 'Idle';
    $('runs').replaceChildren();
    if (!data.runs.length) $('runs').textContent = 'No runs yet';
    for (const r of data.runs) {
      const operations = [button('Log', async () => {
        $('log').textContent = (await call({action:'log',id:r.id})).log || 'No output yet';
        $('logs').hidden = false;
        $('logs').scrollIntoView({behavior:'smooth'});
      })];
      if (r.state === 'running') operations.push(button('Stop', async () => {
        await call({action:'stop',id:r.id}); await refresh();
      }));
      row($('runs'), element('strong', r.engine), when(r.started), states[r.state], ...operations);
    }
    $('plansBox').hidden = !data.plans.length;
    $('plans').replaceChildren();
    for (const p of data.plans) {
      row($('plans'), element('strong',p.remaining ? when(p.next) : 'Finished'),
          p.remaining + ' left', p.last || '', button('Remove',async () => {
            await call({action:'unschedule',id:p.id}); await refresh();
          }));
    }
  } finally { refreshing = false; }
}
const params = obj => { $('params').value = JSON.stringify(obj,null,2); };
async function changeEngine() {
  $('choices').replaceChildren();
  const engine = $('engine').value;
  if (engine === 'mock') params({seconds:3});
  if (engine === 'maa') params({tasks:[{type:'Fight',params:{stage:'1-7',times:1}}]});
  if (engine === 'inspect') params({target:'maa'});
  if (engine === 'maafw') {
    params({tasks:[]});
    project = await call({action:'catalog'});
    if ($('engine').value !== 'maafw') return;
    renderCatalog();
  }
}
function job() {
  return {...JSON.parse($('params').value),engine:$('engine').value,action:'start'};
}
action($('start'), async () => {await call(job()); await refresh();});
action($('schedule'), async () => {
  const first = Math.floor(new Date($('first').value).getTime()/1000);
  if (!(first > Date.now()/1000)) throw Error('Choose a future start time under Schedule.');
  await call({action:'schedule', first, every: Number($('interval').value)*60,
              count:Number($('count').value), job:job()});
  await refresh();
});
action($('refresh'), refresh);
$('hide').onclick = () => { $('logs').hidden = true; };
$('engine').onchange = () => changeEngine().catch(e => notice(e.message));
async function selectNode() {
  selected = $('nodes').value;
  current = project = null;
  $('engine').value = 'mock';
  $('logs').hidden = $('plansBox').hidden = true;
  $('log').textContent = $('runs').textContent = '';
  $('online').textContent = 'Connecting';
  await changeEngine();
  await refresh();
}
$('nodes').onchange = () => selectNode().catch(e => notice(e.message));
async function init() {
  const names = await post('/nodes');
  if (!names.length) throw Error('No client profiles found.');
  for (const n of names) $('nodes').add(new Option(n,n));
  await selectNode();
}
init().catch(e => notice(e.message));
setInterval(() => refresh().catch(e => notice(e.message)), 6000);
