"use strict";
(() => {
 const $=id=>document.getElementById(id);
 const send=(action,payload={})=>window.ipc.postMessage(JSON.stringify({action,...payload}));
 const toggles=[["gesture-enabled","altEnabled"],["alt-enabled","altEnabled"],["hotkey-enabled","hotkeyEnabled"],["auto-speak","autoSpeak"],["speak-hotkey-enabled","speakHotkeyEnabled"],["speak-bubble-enabled","speakBubbleEnabled"],["local-speech-enabled","localSpeechEnabled"],["startup-enabled","startupEnabled"]];
 const voiceHints={ready:"本地合成，44.1 kHz，无需联网。中文仍使用系统或在线发音。",loading:"正在加载离线语音模型（仅首次，约 0.5 秒）…",off:"已关闭：英文改用系统或在线发音。",missing:"尚未安装离线语音包。点“下载”会保存到软件所在目录下的 tts 文件夹，下载完即可使用；在此之前英文使用系统或在线发音。",downloading:"正在下载离线语音包，可以关闭设置窗口，下载会在后台继续。",dlerror:"下载失败：",error:"离线语音加载失败，已改用系统或在线发音。"};
 function renderPack(){
  const pack=snapshot?.voicePack||{},st=pack.status||{},installed=!!pack.installed,busy=!!st.downloading,download=$("pack-download");
  $("pack-path").textContent=pack.path||"";$("pack-path").title=pack.path||"";
  download.hidden=installed&&!busy;download.disabled=busy;
  download.textContent=busy?"下载中…":st.error?"重试下载":"下载（约 155 MB）";
  $("pack-open").hidden=!installed||busy;
  $("pack-progress").hidden=!busy;
  const total=st.total||1,received=Math.min(st.received||0,total),mb=x=>(x/1048576).toFixed(0);
  $("pack-bar").style.width=(st.extracting?100:received/total*100)+"%";
  $("pack-text").textContent=st.extracting?"正在解压…":`${Math.floor(received/total*100)}%（${mb(received)} / ${mb(total)} MB）`;
  return {installed,busy,error:st.error||""};
 }
 function renderVoice(){
  const pack=renderPack(),local=snapshot?.localSpeech||{},state=pack.installed?(local.state==="missing"?"idle":local.state||"idle"):"missing",enabled=$("local-speech-enabled").checked,missing=state==="missing",button=$("preview-voice");
  $("local-speech-enabled").disabled=missing;
  $("local-voice").disabled=missing||!enabled;
  button.disabled=missing||!enabled;
  button.setAttribute("aria-busy",String(state==="loading"));
  button.textContent=local.previewing?(state==="loading"?"加载中":"停止"):"试听";
  const key=pack.busy?"downloading":missing&&pack.error?"dlerror":missing?"missing":state==="error"?"error":!enabled?"off":state==="loading"?"loading":"ready";
  $("voice-hint").textContent=voiceHints[key]+(key==="dlerror"?pack.error:key==="error"&&local.message?`（${local.message}）`:"");
  $("voice-hint").classList.toggle("error",key==="error"||key==="dlerror");
 }
 const providers={codex:"Codex",claude:"Claude"},chosen={codex:"",claude:""};
 let snapshot,dirty=false,provider="",hovered="";
 const modelsOf=key=>(key==="codex"?snapshot.auth?.models:snapshot.claude?.models)||[];
 const isConnected=key=>!!(key==="codex"?snapshot.auth:snapshot.claude)?.connected;
 const options=(select,items)=>select.replaceChildren(...items.map(([value,text,disabled])=>{const option=new Option(text,value);option.disabled=!!disabled;return option}));
 function renderAccount(key){
  const badge=$(key+"-badge"),info=$(key+"-info"),connected=isConnected(key),claude=snapshot.claude||{};
  const busy=key==="codex"?!!snapshot.authBusy:!!claude.busy,failed=key==="claude"&&!connected&&!busy&&!!claude.message;
  info.textContent=key==="codex"?(busy?snapshot.authMessage:connected?snapshot.auth.email||"已连接":"未连接"):busy||failed?claude.message:connected?"使用本机 Claude Code 的登录":"未连接";
  info.classList.toggle("error",failed);
  badge.disabled=busy;badge.classList.toggle("connected",connected);
  badge.textContent=busy?(key==="claude"?"检测中":connected?"处理中":"连接中"):connected?(hovered===key?"断开":"已连接"):failed?(claude.loggedOut?"登录":"重试"):"连接";
  if(key==="codex")badge.title=snapshot.authMessage||(connected?"已连接":"连接 OpenAI 账号");
 }
 function render(){
  if(!snapshot)return;
  for(const key in providers)renderAccount(key);
  if(!dirty){const current=snapshot.config.model||"";provider=current.startsWith("claude:")?"claude":"codex";if(current)chosen[provider]=current}
  if(!isConnected(provider))provider=Object.keys(providers).find(isConnected)||"";
  options($("provider"),[...(provider?[]:[["","请先连接账号"]]),...Object.keys(providers).map(key=>[key,providers[key]+(isConnected(key)?"":"（未连接）"),!isConnected(key)])]);
  $("provider").value=provider;$("provider").disabled=!provider;
  // Only the Codex model list comes from the account and can be refreshed.
  const model=$("model"),refresh=$("refresh-models"),updating=provider==="codex"&&!!snapshot.modelsBusy,models=provider?modelsOf(provider):[];
  refresh.hidden=provider==="claude";refresh.disabled=provider!=="codex"||!!snapshot.authBusy||updating;
  refresh.title=snapshot.modelsMessage||"刷新模型列表";refresh.setAttribute("aria-busy",String(updating));
  options(model,updating?[["","更新中"]]:!provider?[["","请先连接账号"]]:models.length?models.map(m=>[m.id,m.label||m.id]):[["","暂无模型，请刷新"]]);
  if(!updating&&models.length){model.value=chosen[provider]||(provider==="claude"&&snapshot.claude.defaultModel)||"";if(!model.value)model.selectedIndex=0;chosen[provider]=model.value}
  model.disabled=!provider||updating;$("save-settings").disabled=updating;
  if(!dirty){for(const [id,key] of toggles)$(id).checked=snapshot.config[key];$("local-voice").value=String(snapshot.config.localVoice??0)}
  renderVoice();
  requestAnimationFrame(()=>{const dialog=$("settings-dialog"),layout=document.querySelector(".settings-layout"),style=getComputedStyle(dialog);const height=Math.ceil(layout.getBoundingClientRect().height+parseFloat(style.paddingTop)+parseFloat(style.paddingBottom)+2);if(height>dialog.clientHeight)send("settings-height",{height})});
 }
 window.touchdict={applyState(value){snapshot=value;render()},openSettings(){dirty=false;hovered="";render();$("settings-dialog").focus({preventScroll:true})},settingsSaved(){dirty=false;send("close")},notice(message){$("codex-badge").title=message}};
 $("settings-dialog").show();$("settings-dialog").focus({preventScroll:true});$("settings-dialog").addEventListener("change",()=>dirty=true);
 $("cancel-settings").onclick=()=>send("close");
 $("local-speech-enabled").addEventListener("change",renderVoice);
 $("pack-download").onclick=()=>{if(snapshot&&!snapshot.voicePack?.status?.downloading)send("download-voice-pack")};
 $("pack-open").onclick=()=>send("open-voice-pack");
 $("preview-voice").onclick=()=>{if(!snapshot)return;if(snapshot.localSpeech?.previewing)send("stop-preview");else send("preview-voice",{voice:Number($("local-voice").value)})};
 // The existing Windows three-finger gesture is configured to emit left Alt.
 $("gesture-enabled").onchange=()=>{$("alt-enabled").checked=$("gesture-enabled").checked};
 $("alt-enabled").onchange=()=>{$("gesture-enabled").checked=$("alt-enabled").checked};
 for(const key in providers){const badge=$(key+"-badge");badge.onmouseenter=()=>{hovered=key;if(snapshot)renderAccount(key)};badge.onmouseleave=()=>{hovered="";if(snapshot)renderAccount(key)}}
 $("codex-badge").onclick=()=>{if(snapshot&&!snapshot.authBusy)send(isConnected("codex")?"disconnect":"authorize")};
 $("claude-badge").onclick=()=>{if(snapshot&&!snapshot.claude?.busy)send(isConnected("claude")?"disconnect-claude":snapshot.claude?.loggedOut?"login-claude":"connect-claude")};
 $("provider").onchange=()=>{dirty=true;provider=$("provider").value;render()};
 $("model").onchange=()=>{dirty=true;chosen[provider]=$("model").value};
 $("refresh-models").onclick=()=>{if(!snapshot||snapshot.modelsBusy)return;snapshot.modelsBusy=true;render();send("refresh-models")};
 $("save-settings").onclick=()=>{if(!snapshot)return;const config={...snapshot.config,model:$("model").value,localVoice:Number($("local-voice").value)};for(const [id,key] of toggles)config[key]=$(id).checked;send("save-settings",{config})};
 document.addEventListener("keydown",event=>{if(event.key==="Escape")send("close")});document.addEventListener("contextmenu",event=>event.preventDefault());send("ready");
})();
