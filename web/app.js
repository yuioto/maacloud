'use strict';
const $ = id => document.getElementById(id);
const token = location.hash.slice(1) || sessionStorage.getItem('access');
if (token) sessionStorage.setItem('access', token);
history.replaceState(null, '', '/');
let selected = '', project, current, capabilities, refreshing = false;
let refreshAgain = false, formVersion = 0;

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
async function requestNode(req, node) {
  const answer = await post('/node/' + node, req);
  if (!answer.ok) throw Error(answer.error);
  return answer.data;
}
async function call(req, node = selected) {
  const data = await requestNode(req, node);
  if (node !== selected) throw Error('Node selection changed');
  return data;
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
const states = {running:'Running', succeeded:'Completed', cancelled:'Stopped', failed:'Failed', unknown:'Unknown',timed_out:'Timed out',stalled:'No progress'};
function elapsed(r) {
  if (!r.ended && r.state!=='running') return '';
  const seconds=Math.max(0,Math.floor((r.ended || Date.now()/1000)-r.started));
  return seconds<60 ? seconds+'s' : Math.floor(seconds/60)+'m '+seconds%60+'s';
}
const when = n => new Date(n * 1000).toLocaleString('en-GB', {hour12:false});
function logButton(id, text='Log') {
  return button(text, async () => {
    $('log').textContent = (await call({action:'log',id})).log || 'No output yet';
    $('logs').hidden = false;
    $('logs').scrollIntoView({behavior:'smooth'});
  });
}
function showIncidents(data) {
  const open = (data.incidents || []).filter(i => !i.reviewed);
  $('incidentBox').hidden = !open.length;
  $('incidents').replaceChildren();
  const access = [];
  if (data.local_model) access.push('Local model · '+data.local_model);
  for (const role of data.delegates || []) access.push(role === 'assistant' ? 'User agent' : 'Responder');
  $('delegates').textContent = access.join(' / ') || 'Manual review';
  const kinds = {...states,missed:'Missed',interrupted:'Interrupted',start_failed:'Failed to start'};
  const decisions = {
    review:'Flagged for review',pause:'Schedule paused',managed:'Schedule edited by owner',
    review_network:'Possible network error · Check the device connection',
    review_login:'Possible sign-in request · Sign in directly on the device',
    review_update:'Possible update required · Check the installed client',
    review_maintenance:'Possible maintenance · Check service availability',
    review_dialog:'Possible blocking dialog · Inspect the screen before continuing'
  };
  for (const item of open) {
    const checks = {verified:'Expected image matched',changed:'Screen changed · unverified',unchanged:'No visible change',unknown:'Result unknown'};
    let outcome = decisions[item.decision] || '';
    if (item.decision === 'probe') outcome = 'Device check · ' + (states[item.probe_state] || 'Result unavailable');
    if (item.decision === 'recover') outcome = item.button + ' · ' + checks[item.outcome];
    if (item.actor && item.actor !== 'owner') outcome = item.actor + ' · ' + outcome;
    if (item.observations) outcome += ' · ' + item.observations + ' crop request' + (item.observations === 1 ? '' : 's');
    if (item.phase === 'scale_mismatch') {
      outcome = [outcome, 'Set UI scale to 100% under Settings > Game before starting another task.'].filter(Boolean).join(' · ');
    }
    const actions = [];
    if (item.engine !== 'schedule') actions.push(logButton(item.id));
    if (item.probe) actions.push(logButton(item.probe,'Check log'));
    actions.push(button('Mark reviewed',async () => {
      await call({action:'acknowledge',id:item.id});
      await refresh();
    }));
    row($('incidents'),element('strong',item.engine+' · '+(kinds[item.kind] || item.kind)+(item.phase && item.phase!=='worker' ? ' · '+item.phase.replaceAll('_',' ') : '')),
      element('span',when(item.raised)),element('span',outcome),...actions);
  }
}
async function refresh() {
  if (!selected) return;
  if (refreshing) { refreshAgain = true; return; }
  refreshing = true;
  try {
    const {online,sleeping} = await call({action:'seen'});
    $('online').textContent = online ? '● Online' : sleeping ? '○ Sleeping' : '○ Offline';
    $('online').classList.toggle('ok',online);
    $('sleepHint').hidden = $('wake').hidden = online;
    if (!online) {
      capabilities=null;
      $('sleepHint').textContent = sleeping ?
        'This worker is asleep. Wake it to refresh its state. Saved schedules remain on the worker.' :
        'No recent heartbeat. For an on-demand node, choose Wake node. A fixed node must be running on its host.';
      $('busy').textContent = 'Last known state';
      if (!peer) mediaState(false,sleeping ? 'Node sleeping' : 'Node offline');
      return;
    }
    const observed = session;
    const data = await call({action:'status'});
    capabilities=data;
    if (data.elastic) $('online').textContent = '● Online · Elastic';
    showIncidents(data);
    // An old status response cannot retire a newly established session.
    if (observed && observed===session && 'session_id' in data && data.session_id!==observed)
      clearPeer();
    recipes(data.templates||[]);
    if (!peer) mediaState(false,'Disconnected');
    current = data.runs.find(r => r.state === 'running');
    $('busy').textContent = manual ? 'In control' : current ? 'Running' : data.busy ? 'In control' : 'Idle';
    $('runs').replaceChildren();
    if (!data.runs.length) $('runs').textContent = 'No runs yet';
    for (const r of data.runs) {
      const operations = [logButton(r.id)];
      if (r.state === 'running') operations.push(button('Stop', async () => {
        await call({action:'stop',id:r.id}); await refresh();
      }));
      row($('runs'), element('strong', (r.assistant ? 'Assistant · ' : '')+(r.label||r.engine)), element('span',when(r.started)),
        element('span',states[r.state]+' '+elapsed(r)), ...operations);
    }
    $('plansBox').hidden = !data.plans.length;
    $('plans').replaceChildren();
    for (const p of data.plans) {
      const status = {claimed:'Claimed',failed:'Failed to start',missed:'Missed',interrupted:'Interrupted'};
      const last = p.last ? status[p.last] || logButton(p.last,'Last log') : '';
      const toggle = p.remaining ? button(p.paused?'Resume':'Pause',async()=>{
        await call({action:p.paused?'resume':'pause',id:p.id});
        await refresh();
      }) : '';
      const skip = p.remaining && !p.paused ? button('Skip once', async()=>{
        if (!confirm('Skip the run at '+when(p.next)+'? This counts as one run. Future times stay the same.')) return;
        await call({action:'skip',id:p.id,next:p.next});
        await refresh();
      }) : '';
      row($('plans'), element('strong',p.label||'Schedule'),
          element('span',!p.remaining?'Finished':p.paused?'Paused':when(p.next)),
          element('span',p.remaining + ' left'), last, skip, toggle, button('Remove',async () => {
            await call({action:'unschedule',id:p.id}); await refresh();
          }));
    }
  } finally {
    refreshing = false;
    if (refreshAgain) {
      refreshAgain = false;
      await refresh();
    }
  }
}
const params = obj => { $('params').value = JSON.stringify(obj,null,2); };
function dailyTasks(fields, allowed, settings) {
  const group=element('fieldset','');
  group.append(element('legend','Run in this order'));
  fields.className='options';
  fields.append(group, element('small','Uses natural Sanity only. Annihilation may consume a Proxy Card. Check the weekly limit in the game.'));
  const entries=[];
  function step(type, title, checked, options=settings[type]) {
    if (!allowed.includes(type)) return;
    const box=element('input','');
    box.type='checkbox';
    box.checked=checked;
    box.onchange=update;
    const label=element('label','');
    label.append(box,title);
    group.append(label);
    entries.push({box,task:{type,params:options}});
  }
  function update() {
    params({tasks:entries.filter(e=>e.box.checked).map(e=>e.task)});
  }
  step('StartUp','Wake the CN client',true);
  step('Fight','Auto-deploy 1-7 once',false);
  step('Fight','Run Annihilation once',false,{...settings.Fight,stage:'Annihilation'});
  step('Mall','Visit friends and collect credits without shopping',true);
  step('Infrast','Rotate base staff without using drones',false);
  step('Award','Claim daily and weekly rewards',true);
  update();
}
function renderClassic() {
  const tasks = capabilities?.maa_tasks || [];
  params({tasks:[]});
  if (!tasks.length) return notice('This node has no classic MAA tasks enabled. Check maa and maa_tasks in local.json.');
  const desktop = ['x11','rrwl'].includes(capabilities.maa_backend);
  if (!desktop && !capabilities.adb) notice('Set the ADB serial in local.json on the node before running game tasks.');
  if (desktop && !capabilities.maa_input) notice('This window is read-only. Enable x11.input on the node to run tasks.');
  const labels = {Fight:'Farm stage',StartUp:'Wake client',Recruit:'Recruitment',Infrast:'Base shifts',
    Mall:'Collect credits',Award:'Claim rewards',Roguelike:'Integrated Strategies',Reclamation:'Reclamation Algorithm'};
  const select=element('select','');
  const fields=element('div','');
  for (const name of tasks) select.add(new Option(labels[name] ? labels[name]+' · '+name : name,name));
  if (tasks.includes('StartUp') && tasks.includes('Award'))
    select.add(new Option('CN daily routine',''));
  const label = desktop ? 'MaaCore · '+capabilities.maa_backend+' window' : 'MaaCore · Allowed tasks';
  $('choices').replaceChildren(element('label',label),select,fields);
  if (desktop) $('choices').append(element('small','Sign in to Arknights for PC, use a 16:9 window and set the UI scale to 100% under Settings → Game.'));
  select.onchange=()=>{
    fields.replaceChildren();
    fields.className='';
    const type=select.value;
    const defaults={
      Fight:{stage:'1-7',times:1,series:1,medicine:0,medicine_expire_days:0,stone:0},
      StartUp:{client_type:'Official',start_game_enabled:!desktop},
      Recruit:{select:[4,5,6],confirm:[],times:0,refresh:false,set_time:false,expedite:false},
      Infrast:{mode:0,facility:['Mfg','Trade','Control','Power','Reception','Office','Dorm'],
        drones:'_NotUse',replenish:false,reception_send_clue:false,reception_clue_exchange:false},
      Mall:{visit_friends:true,shopping:false,credit_fight:false,force_shopping_if_credit_full:false},
      Award:{award:true,mail:false,recruit:false}
    };
    if (!type) return dailyTasks(fields,tasks,defaults);
    const settings=defaults[type] || {};
    const show=()=>params({tasks:[{type,params:settings}]});
    function field(key,title,numeric=false) {
      const input=element('input','');
      input.value=settings[key];
      input.required=true;
      if (numeric) {input.type='number'; input.min='1'; input.step='1';}
      input.oninput=()=>{
        settings[key]=numeric ? input.valueAsNumber : input.value.trim();
        show();
      };
      const label=element('label',title);
      label.append(input);
      fields.append(label);
    }
    if (type==='Fight') {
      field('stage','Stage');
      field('times','Runs',true);
    } else if (type==='StartUp') field('client_type','Client version');
    show();
  };
  select.onchange();
}
async function changeEngine() {
  const version = ++formVersion;
  notice();
  $('choices').replaceChildren();
  const engine = $('engine').value;
  $('editor').open = engine==='mock';
  if (engine === 'mock') params({seconds:3});
  if (engine === 'maa') renderClassic();
  if (engine === 'inspect') {
    const choice=element('select','');
    choice.add(new Option('Classic MAA','maa'));
    if (capabilities?.maa && ['x11','rrwl'].includes(capabilities.maa_backend))
      choice.add(new Option('MaaCore · Window capture (read-only)','maa_window'));
    choice.add(new Option('MaaFramework · PI v2','maafw'));
    if (capabilities?.adb) choice.add(new Option('Android boot status','adb'));
    if (capabilities?.rrwl) choice.add(new Option('rrwl window status','rrwl'));
    choice.onchange=()=>params({target:choice.value});
    $('choices').replaceChildren(element('label','Inspect'),choice);
    choice.onchange();
  }
  if (engine === 'maafw') {
    params({tasks:[]});
    const catalog = await call({action:'catalog'});
    if (version !== formVersion) return;
    project = catalog;
    renderCatalog();
    if (project.adb && !capabilities?.adb) notice('Project loaded. Set the ADB serial in local.json on the node before running game tasks.');
  }
  if (capabilities?.game_launch && ['maa','maafw'].includes(engine))
    $('choices').append(element('small','The node will reuse an existing game window or launch the game with its local profile. Stopping a task leaves the game open.'));
}
function job() {
  for (const input of $('choices').querySelectorAll('input')) {
    if (!input.reportValidity()) throw Error('Check the task parameters.');
  }
  const request = {...JSON.parse($('params').value),engine:$('engine').value,action:'start'};
  if (!$('timeout').reportValidity()) throw Error('Check the time limit.');
  if ($('timeout').value) request.timeout=$('timeout').valueAsNumber;
  return request;
}
action($('start'), async () => {await call(job()); await refresh();});
function recipes(items, selectedName=$('recipes').value) {
  $('recipeList').hidden=!items.length;
  $('recipes').replaceChildren(...items.map(t=>new Option(t.name+' · '+t.label,t.name)));
  if (items.some(t=>t.name===selectedName)) $('recipes').value=selectedName;
}
action($('saveRecipe'), async()=>{
  const name=$('recipeName').value.trim();
  if (!name) throw Error('Enter a recipe name.');
  const replace=Array.from($('recipes').options).some(item=>item.value===name);
  if (replace && !confirm('Replace recipe “'+name+'”? Existing schedules will stay the same.')) return;
  await call({action:'template_save',name,replace,job:job()});
  recipes(await call({action:'templates'}),name);
});
function editRecipe(request) {
  const {engine,timeout,action:op,...body}=request;
  if (op!=='start') throw Error('Invalid recipe');
  ++formVersion;
  $('engine').value=engine;
  $('timeout').value=timeout??'';
  $('choices').replaceChildren(element('label','Recipe loaded. Review the parameters.'),
    button('Reset form',changeEngine));
  params(body);
  $('editor').open=true;
  $('params').focus();
}
action($('loadRecipe'), async()=>{
  const version=++formVersion;
  const name=$('recipes').value;
  const saved=await call({action:'template_get',name});
  if (version!==formVersion) return;
  editRecipe(saved);
  $('recipeName').value=name;
});
action($('appendRecipe'), async()=>{
  const base=job();
  const version=++formVersion;
  const extra=await call({action:'template_get',name:$('recipes').value});
  if (version!==formVersion) return;
  if (base.engine!==extra.engine || !Array.isArray(base.tasks) || !Array.isArray(extra.tasks)
      || base.preset || extra.preset || base.global || extra.global || base.pretask || extra.pretask) {
    throw Error('Append requires task lists for the same engine without presets, global options or pre-tasks.');
  }
  base.tasks.push(...extra.tasks);
  editRecipe(base);
  $('recipeName').value='';
});
action($('deleteRecipe'),async()=>{
  const name=$('recipes').value;
  if (!confirm('Delete recipe “'+name+'”? Existing schedules will stay the same.')) return;
  await call({action:'template_delete',name});
  recipes(await call({action:'templates'}));
  if ($('recipeName').value===name) $('recipeName').value='';
});
$('daily').onclick=()=>{
  $('interval').value='1440';
  $('count').value='30';
  $('grace').value='15';
};
action($('schedule'), async () => {
  const first = Math.floor(new Date($('first').value).getTime()/1000);
  if (!(first > Date.now()/1000)) throw Error('Choose a future start time under Schedule.');
  for (const id of ['interval','count','grace']) {
    if (!$(id).value || !$(id).reportValidity()) throw Error('Check the schedule settings.');
  }
  await call({action:'schedule', first, every: Number($('interval').value)*60,grace:Number($('grace').value)*60,
              count:Number($('count').value), job:job()});
  await refresh();
});
action($('refresh'), refresh);
action($('wake'), async () => {
  const node = selected;
  $('wake').textContent = 'Waking…';
  try {
    await call({action:'wake'},node);
    await refresh();
  } finally {
    $('wake').textContent = 'Wake node';
  }
});
$('hide').onclick = () => { $('logs').hidden = true; };
$('engine').onchange = () => changeEngine().catch(e => notice(e.message));
for (const id of ['choices','params']) $(id).oninput = () => { ++formVersion; };
async function selectNode() {
  selected = $('nodes').value;
  current = project = capabilities = null;
  recipes([]);
  $('recipeName').value='';
  $('engine').value = 'mock';
  $('timeout').value=$('first').value='';
  $('timing').open=false;
  $('interval').value=0;
  $('count').value=$('grace').value=1;
  $('logs').hidden = $('plansBox').hidden = true;
  showIncidents({});
  $('log').textContent = $('runs').textContent = '';
  $('online').textContent = 'Connecting';
  $('sleepHint').hidden = $('wake').hidden = true;
  $('online').classList.remove('ok');
  $('busy').textContent = '';
  mediaState(false,'Disconnected');
  await changeEngine();
  await refresh();
}
$('nodes').onchange = () => selectNode().catch(e => notice(e.message));
let ice=[];
async function init() {
  ice=await post("/ice");
  const names = await post('/nodes');
  if (!names.length) throw Error('No client profiles found.');
  for (const n of names) $('nodes').add(new Option(n,n));
  await selectNode();
}
init().catch(e => notice(e.message));
setInterval(() => refresh().catch(e => notice(e.message)), 6000);

function optionControl(opt, label, selected, change) {
  if (opt.type==='checkbox') {
    const box=element('fieldset','');
    const min=opt.min_count??0, max=opt.max_count??opt.cases.length;
    box.append(element('legend',label+(min || opt.max_count!=null ? ' (choose '+min+' to '+max+')' : '')));
    for (const c of opt.cases) {
      const choice=element('label','');
      const input=element('input','');
      input.type='checkbox';
      input.checked=selected.includes(c.name);
      input.disabled=!input.checked && selected.length>=max;
      if (selected.length<min) input.setCustomValidity('Select at least '+min+' options');
      input.onchange=()=>change(input.checked ? [...selected,c.name] : selected.filter(x=>x!==c.name));
      choice.append(input,c.label||c.name);
      box.append(choice);
    }
    return box;
  }
  const yes=opt.cases.find(c=>/^y(es)?$/i.test(c.name));
  const no=opt.cases.find(c=>/^no?$/i.test(c.name));
  const wrapper=element('label',label);
  if (opt.type==='switch' && yes && no && opt.cases.length===2) {
    wrapper.className='toggle';
    const input=element('input','');
    input.type='checkbox';
    input.setAttribute('role','switch');
    input.checked=selected.includes(yes.name);
    input.onchange=()=>change(input.checked?yes.name:no.name);
    wrapper.append(input);
  } else {
    const input=element('select','');
    for (const c of opt.cases) input.add(new Option(c.label||c.name,c.name,false,selected.includes(c.name)));
    input.onchange=()=>change(input.value);
    wrapper.append(input);
  }
  return wrapper;
}
function renderCatalog() {
  const select = element('select','');
  const fields = element('div','');
  fields.className='options';
  const items = [...project.tasks,...project.presets];
  items.forEach((t,i) => {
    const label=t.label || t.name;
    // Some headless installations lack an emoji font. Preserve the real task ID.
    const title=label.replace(/^[\p{Extended_Pictographic}\uFE0F\u200D]+\s*/u,'') || label;
    select.add(new Option((i>=project.tasks.length?'Preset · ':'')+title,i));
  });
  $('choices').replaceChildren(element('label',project.name+' · '+project.controller),select,fields);
  function choose() {
    const t = items[Number(select.value)];
    fields.replaceChildren();
    fields.scrollTop=0;
    if (!t) return;
    if (Number(select.value)>=project.tasks.length) return params({preset:t.name});
    const values = Object.create(null);
    function paint() {
      const scroll=fields.scrollTop;
      const active = Object.create(null);
      fields.replaceChildren();
      const seen = new Set();
      function add(name) {
        const opt = project.options[name];
        if (!opt || seen.has(name)) return;
        seen.add(name);
        const label = opt.label || name;
        if (opt.locked) {
          fields.append(element('p',label+' has a password field. Sign in locally to use this project.'));
          return;
        }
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
          const chosen = values[name] ?? opt.default_case ?? (opt.type==='checkbox' ? [] : opt.cases[0].name);
          const list = Array.isArray(chosen) ? chosen : [chosen];
          fields.append(optionControl(opt,label,list,value=>{
            values[name] = value;
            paint();
          }));
          if (name in values) active[name]=chosen;
          for (const c of opt.cases) if (list.includes(c.name)) (c.option||[]).forEach(add);
        }
        (opt.option||[]).forEach(add);
      }
      (t.option||[]).forEach(add);
      fields.scrollTop=scroll;
      params({tasks:[{name:t.name,option:active}]});
    }
    paint();
  }
  select.onchange=choose;
  choose();
}

const screenVideo = $('video');
let peer, channel, session, manual, closing = false;
function send(event) {
  if (manual && channel?.readyState==='open') channel.send(JSON.stringify(event));
}
function mediaState(running, text) {
  if (manual) $('busy').textContent='In control';
  $('start').disabled = Boolean(manual) || closing;
  $('nodes').disabled = running || closing;
  $('view').disabled = running || closing || !capabilities?.video;
  $('control').disabled = running || closing || !capabilities?.video || !capabilities.control;
  if (!running) $('idle').textContent = capabilities?.video ?
    'Choose Watch or Take control to connect directly' : 'Set video to rrwl, x11 or adb in the node’s local.json';
  $('disconnect').disabled = !running;
  $('media').textContent = closing ? 'Releasing input…' : text;
}
function clearPeer() {
  const old = peer;
  peer = channel = session = manual = null;
  old?.close();
  screenVideo.srcObject = null;
  screenVideo.hidden = true;
  $('idle').hidden = false;
  mediaState(false, 'Disconnected');
}
async function closePeer() {
  if (closing) return;
  const id = session, node = selected;
  // An established seat belongs to the worker until its signed reply.
  // Cancelling an offer that has no ID can still switch nodes immediately.
  closing = Boolean(id);
  try { send({type:'release'}); } catch { /* The node also releases on disconnect. */ }
  clearPeer();
  if (id) {
    try {
      await requestNode({action:'disconnect',id}, node);
    } finally {
      closing = false;
      if (node === selected && !peer) mediaState(false,'Disconnected');
    }
    if (node===selected) await refresh();
  }
}
async function connect(control) {
  notice();
  if (peer || closing) return;
  const pc = peer = new RTCPeerConnection({iceServers:ice});
  try {
    await openPeer(pc,control);
  } catch (e) {
    if (pc!==peer) return;
    await closePeer().catch(()=>{});
    throw e;
  }
}
async function openPeer(pc,control) {
  const node = selected;
  let stop_run_id = control ? current?.id : undefined;
  if (stop_run_id) {
    mediaState(true,'Checking the running task…');
    const status = await call({action:'status'},node);
    if (pc!==peer) return;
    const active = status.runs.find(run=>run.state==='running');
    if (!active) {
      current = stop_run_id = undefined;
    } else if (active.id!==stop_run_id) {
      throw Error('The active task changed. Check it before taking control again.');
    } else if (!confirm('Stop the current task and take control? The task will stay stopped even if the connection fails.')) {
      return closePeer();
    }
  }
  mediaState(true,'Exchanging encrypted signals…');
  pc.addTransceiver('video',{direction:'recvonly'});
  if (control) channel = pc.createDataChannel('input',{ordered:true});
  pc.ontrack = e => {
    if (pc!==peer) return;
    screenVideo.srcObject = new MediaStream([e.track]);
    screenVideo.hidden = false;
    $('idle').hidden = true;
  };
  pc.onconnectionstatechange = () => {
    if (pc!==peer) return;
    if (pc.connectionState==='connected') mediaState(true,manual?'Control · Direct':'Watching · Direct');
    if (['failed','closed','disconnected'].includes(pc.connectionState))
      closePeer().catch(e=>notice(e.message));
  };
  await pc.setLocalDescription(await pc.createOffer());
  if (pc.iceGatheringState!=='complete') await new Promise(resolve => {
    const timeout=setTimeout(resolve,5000);
    pc.onicegatheringstatechange=()=>{if(pc.iceGatheringState==='complete'){clearTimeout(timeout);resolve();}};
  });
  if (pc!==peer) return;
  // Cancellation may enable a different node while the old answer is in flight.
  const answer = await requestNode({action:'offer',control,stop_run_id,sdp:pc.localDescription.sdp},node);
  if (pc!==peer) return requestNode({action:'disconnect',id:answer.id},node);
  manual = answer.control;
  session = answer.id;
  await pc.setRemoteDescription({type:'answer',sdp:answer.sdp});
  if (stop_run_id && pc===peer) {
    current = null;
    refresh().catch(e=>notice(e.message));
  }
}
for (const id of ['control','view']) $(id).onclick = () => connect(id==='control').catch(e=>notice(e.message));
$('disconnect').onclick = () => closePeer().catch(e=>notice(e.message));
function pointer(e,type) {
  if (!manual || !screenVideo.videoWidth) return;
  const box=screenVideo.getBoundingClientRect();
  const scale=Math.min(box.width/screenVideo.videoWidth,box.height/screenVideo.videoHeight);
  const w=scale*screenVideo.videoWidth,h=scale*screenVideo.videoHeight;
  const clamp=v=>Math.max(0,Math.min(1,v));
  send({type,x:clamp((e.clientX-box.left-(box.width-w)/2)/w),
             y:clamp((e.clientY-box.top-(box.height-h)/2)/h)});
}
screenVideo.onpointerdown=e=>{
  screenVideo.focus();
  screenVideo.setPointerCapture(e.pointerId);
  pointer(e,'down');
};
screenVideo.onpointermove=e=>{if(channel?.bufferedAmount<16384)pointer(e,'move');};
screenVideo.onpointerup=e=>pointer(e,'up');
screenVideo.onpointercancel=screenVideo.onblur=()=>send({type:'release'});
const keys={Escape:1,Backspace:14,Tab:15,Enter:28,ControlLeft:29,ShiftLeft:42,
  ShiftRight:54,AltLeft:56,Space:57,ArrowUp:103,ArrowLeft:105,ArrowRight:106,ArrowDown:108};
for (const [row,base] of [['QWERTYUIOP',16],['ASDFGHJKL',30],['ZXCVBNM',44]])
  Array.from(row,(c,i)=>{keys['Key'+c]=base+i;});
Array.from('1234567890',(c,i)=>{keys['Digit'+c]=i+2;});
screenVideo.onkeydown=screenVideo.onkeyup=e=>{
  if (manual && keys[e.code]) {
    e.preventDefault();
    if (!e.repeat) send({type:'key',code:keys[e.code],down:e.type==='keydown'});
  }
};
window.addEventListener('pagehide',()=>{send({type:'release'});peer?.close();});
