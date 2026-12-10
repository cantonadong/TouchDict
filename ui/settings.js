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
 let snapshot,dirty=false,accountHovered=false,selectedModel="";
 function accountLabel(){const connected=!!snapshot?.auth?.connected;$("auth-badge").textContent=connected?(accountHovered?"断开":"已连接"):"连接"}
 function render(){
  if(!snapshot)return;
  const auth=snapshot.auth||{},busy=snapshot.authBusy;
  $("account-name").textContent=auth.email||"";
  accountLabel();
  $("auth-badge").classList.toggle("connected",!!auth.connected);
  $("auth-badge").title=snapshot.authMessage||(auth.connected?"已连接":"连接 OpenAI 账号");
  $("auth-badge").disabled=busy;
  $("refresh-models").disabled=!auth.connected||busy||snapshot.modelsBusy;
  $("refresh-models").title=snapshot.modelsMessage||"刷新模型列表";
  $("refresh-models").setAttribute("aria-busy",String(!!snapshot.modelsBusy));
  const model=$("model"),previous=model.value||selectedModel,models=auth.models||[];
  model.disabled=!!snapshot.modelsBusy;
  $("save-settings").disabled=!!snapshot.modelsBusy;
  model.replaceChildren();
  if(snapshot.modelsBusy){const option=document.createElement("option");option.value="";option.textContent="更新中";model.append(option)}
  else if(!models.length){const option=document.createElement("option");option.value="";option.textContent="请先连接账号";model.append(option)}
  else{for(const item of models){const option=document.createElement("option");option.value=item.id;option.textContent=item.label||item.id.replace("chatgpt:","");model.append(option)}model.value=dirty&&models.some(m=>m.id===previous)?previous:snapshot.config.model;if(!model.value)model.selectedIndex=0}
  if(!snapshot.modelsBusy)selectedModel=model.value;
  if(!dirty){for(const [id,key] of toggles)$(id).checked=snapshot.config[key];$("local-voice").value=String(snapshot.config.localVoice??0)}
  renderVoice();
  requestAnimationFrame(()=>{const dialog=$("settings-dialog"),layout=document.querySelector(".settings-layout"),style=getComputedStyle(dialog);const height=Math.ceil(layout.getBoundingClientRect().height+parseFloat(style.paddingTop)+parseFloat(style.paddingBottom)+2);if(height>dialog.clientHeight)send("settings-height",{height})});
 }
 window.touchdict={applyState(value){snapshot=value;render()},openSettings(){dirty=false;accountHovered=false;render();$("settings-dialog").focus({preventScroll:true})},settingsSaved(){dirty=false;send("close")},notice(message){$("auth-badge").title=message}};
 $("settings-dialog").show();$("settings-dialog").focus({preventScroll:true});$("settings-dialog").addEventListener("change",()=>dirty=true);
 $("cancel-settings").onclick=()=>send("close");
 $("local-speech-enabled").addEventListener("change",renderVoice);
 $("pack-download").onclick=()=>{if(snapshot&&!snapshot.voicePack?.status?.downloading)send("download-voice-pack")};
 $("pack-open").onclick=()=>send("open-voice-pack");
 $("preview-voice").onclick=()=>{if(!snapshot)return;if(snapshot.localSpeech?.previewing)send("stop-preview");else send("preview-voice",{voice:Number($("local-voice").value)})};
 // The existing Windows three-finger gesture is configured to emit left Alt.
 $("gesture-enabled").onchange=()=>{$("alt-enabled").checked=$("gesture-enabled").checked};
 $("alt-enabled").onchange=()=>{$("gesture-enabled").checked=$("alt-enabled").checked};
 $("auth-badge").onmouseenter=()=>{accountHovered=true;accountLabel()};$("auth-badge").onmouseleave=()=>{accountHovered=false;accountLabel()};
 $("auth-badge").onclick=()=>{if(snapshot&&!snapshot.authBusy)send(snapshot.auth?.connected?"disconnect":"authorize")};$("refresh-models").onclick=()=>{if(!snapshot||snapshot.modelsBusy)return;selectedModel=$("model").value;snapshot.modelsBusy=true;render();send("refresh-models")};
 $("save-settings").onclick=()=>{if(!snapshot)return;const config={...snapshot.config,model:$("model").value,localVoice:Number($("local-voice").value)};for(const [id,key] of toggles)config[key]=$(id).checked;send("save-settings",{config})};
 document.addEventListener("keydown",event=>{if(event.key==="Escape")send("close")});document.addEventListener("contextmenu",event=>event.preventDefault());send("ready");
})();
