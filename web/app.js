// The loader, and the only JavaScript in the app.
//
// A wasm module cannot be fetched and instantiated by the page itself, so this
// fetches the module's blocks, concatenates them, and hands the bytes to
// wasm-bindgen's init; `#[wasm_bindgen(start)]` in `crates/tile-webapp/src/lib.rs`
// then builds the whole UI.
//
// The module does not ship as one file: `tile-cas` split it into raw IPLD
// blocks, each stored under its CID in `cas/` and linked from `app.car`.
// The block list is generated data (`tile_cas.js`), not logic — every file
// fetched here is immutable, so a redeploy only re-downloads the blocks that changed.

import init, { memory } from "./tile_webapp.js";
import { module_blocks, module_size, fetch_cid } from "./tile_cas.js";
import { fetch_cas } from "./tile_cas.js";

// App state
let app_state = {
    current_cid: null,
    tiles: []
};

// DOM elements
const body_input = document.getElementById('body');
const detect_status = document.getElementById('status');
const output_display = document.getElementById('output');
const cid_display = document.getElementById('cid-display');
const publish_btn = document.getElementById('publish-btn');
const load_ipfs_btn = document.getElementById('load-ipfs-btn');
const ipfs_input = document.getElementById('ipfs-input');
const save_btn = document.getElementById('save-btn');

// Initialize the app
async function main() {
    // Check if init is available
    if (typeof init === 'undefined') {
        console.warn('init not yet loaded, waiting...');
        await new Promise(r => setTimeout(r, 500));
        return main();
    }
    
    const parts = await Promise.all(
        module_blocks.map((cid) => fetch_cas(cid).then((answer) => answer.arrayBuffer())),
    );
    const bytes = new Uint8Array(module_size);
    let offset = 0;
    for (let part of parts) {
        if (part) {
            bytes.set(new Uint8Array(part), offset);
            offset += part.byteLength;
        }
    }
    
    await init(bytes);
    
    // Now the wasm module is running, set up event listeners
    setup_event_listeners();
}

function setup_event_listeners() {
    // Auto-detect on typing
    body_input.addEventListener('input', () => {
        clearTimeout(window.detect_timer);
        window.detect_timer = setTimeout(() => {
            auto_detect();
        }, 150);
    });

    // Load tile from IPFS
    load_ipfs_btn.addEventListener('click', async () => {
        const cid = ipfs_input.value.trim();
        if (!cid) {
            alert("Please enter a CID");
            return;
        }
        await load_tile_from_ipfs(cid);
    });

    // Publish tile to pastebin
    publish_btn.addEventListener('click', async () => {
        await publish_tile();
    });

    // Save tile
    save_btn.addEventListener('click', () => {
        save_tile();
    });

    // Auto-detect on load
    auto_detect();
}

async function auto_detect() {
    const content = body_input.value.trim();
    if (!content) return;
    
    try {
        const response = await fetch('http://127.0.0.1:8860/tiles/detect', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ content, title: '', mime: '' }),
        });
        const result = await response.json();
        
        if (result.detected) {
            detect_status.innerHTML = `<strong style="color:#9fe09f">${result.tile}</strong> — detected, ${result.tile_html?.length || 0} byte fragment`;
            document.getElementById('badge').innerHTML = result.tile;
            document.getElementById('badge').className = 'badge';
        } else {
            detect_status.innerHTML = '<span style="color:#e8a0a0">No tile detected</span>';
            document.getElementById('badge').innerHTML = '';
            document.getElementById('badge').className = 'badge hidden';
        }
    } catch (error) {
        console.error('Detection error:', error);
        detect_status.innerHTML = `<span style="color:#e8a0a0">Detection error: ${error.message}</span>`;
    }
}

async function load_tile_from_ipfs(cid) {
    try {
        const response = await fetch(`http://127.0.0.1:8860/ipfs/${cid}`);
        if (!response.ok) {
            throw new Error(`HTTP ${response.status}: ${response.statusText}`);
        }
        
        const content_type = response.headers.get('content-type') || 'application/octet-stream';
        
        if (content_type.includes('wasm')) {
            // It's a WASM module, store for later use
            app_state.current_cid = cid;
            alert("WASM tile loaded: " + cid);
            return;
        }
        
        const text = await response.text();
        body_input.value = text;
        body_input.dispatchEvent(new Event('input'));
        app_state.current_cid = cid;
        cid_display.textContent = `CID: ${cid}`;
        cid_display.style.display = 'block';
    } catch (error) {
        alert("Failed to load tile from IPFS: " + error.message);
    }
}

async function publish_tile() {
    const content = body_input.value.trim();
    if (!content) {
        alert("Nothing to publish");
        return;
    }
    
    try {
        const title = document.getElementById('title-input')?.value || 'untitled';
        const formData = new FormData();
        formData.append('file', new Blob([content], { type: 'text/plain' }), title + '.txt');
        formData.append('title', title);
        formData.append('description', 'Published from tile-service web app');
        
        const response = await fetch('http://127.0.0.1:8090/upload', {
            method: 'POST',
            body: formData,
        });
        
        const result = await response.json();
        
        if (result.cid) {
            app_state.current_cid = result.cid;
            cid_display.textContent = `CID: ${result.cid}`;
            cid_display.style.display = 'block';
            alert(`Tile published successfully!\nCID: ${result.cid}\nPermalink: ${result.permalink || '/paste/' + result.id}`);
        } else {
            alert("Publish failed: " + JSON.stringify(result));
        }
    } catch (error) {
        alert("Publish failed: " + error.message);
    }
}

function save_tile() {
    const content = body_input.value.trim();
    if (!content) {
        alert("Nothing to save");
        return;
    }
    
    const blob = new Blob([content], { type: 'text/plain' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'tile-' + Date.now() + '.txt';
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    URL.revokeObjectURL(url);
}

// Start
main();