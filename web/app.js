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

function renderCatalog() {
  const select = element('select','');
  const fields = element('div','');
  const items = [...project.tasks,...project.presets];
  items.forEach((t,i) => select.add(new Option((i>=project.tasks.length?'Preset · ':'')+(t.label||t.name),i)));
  $('choices').replaceChildren(element('label',project.name+' · '+project.controller),select,fields);
  function choose() {
    const t = items[Number(select.value)];
    fields.replaceChildren();
    if (!t) return;
    if (Number(select.value)>=project.tasks.length) return params({preset:t.name});
    const values = Object.create(null);
    function paint() {
      const active = Object.create(null);
      fields.replaceChildren();
      const seen = new Set();
      function add(name) {
        const opt = project.options[name];
        if (!opt || seen.has(name)) return;
        seen.add(name);
        const label = opt.label || name;
        const show = () => params({tasks:[{name:t.name,option:active}]});
        if (opt.inputs || opt.hotkeys) {
          const group = values[name] ||= Object.create(null);
          for (const spec of opt.inputs || opt.hotkeys) {
            const input = element('input','');
            input.value = group[spec.name] ?? spec.default ?? '';
            input.oninput = () => { group[spec.name]=input.value; active[name]=group; show(); };
            fields.append(element('label',spec.label || label),input);
          }
          if (Object.keys(group).length) active[name]=group;
        } else {
          const input = element('select','');
          input.multiple = opt.type==='checkbox';
          const chosen = values[name] ?? opt.default_case ?? (input.multiple ? [] : opt.cases[0].name);
          const list = Array.isArray(chosen) ? chosen : [chosen];
          for (const c of opt.cases) input.add(new Option(c.label||c.name,c.name,false,list.includes(c.name)));
          input.onchange = () => {
            values[name] = input.multiple ? Array.from(input.selectedOptions,x=>x.value) : input.value;
            paint();
          };
          fields.append(element('label',label),input);
          if (name in values) active[name]=chosen;
          for (const c of opt.cases) if (list.includes(c.name)) (c.option||[]).forEach(add);
        }
        (opt.option||[]).forEach(add);
      }
      (t.option||[]).forEach(add);
      params({tasks:[{name:t.name,option:active}]});
    }
    paint();
  }
  select.onchange=choose;
  choose();
}
