// An ordinary fal app: nothing in it knows about Kilit.
//
//   kilit request FAL_KEY --host fal.run
//   kilit run -- node server.js
const http = require("node:http");

const page = `<!doctype html><meta charset="utf-8"><title>Image page</title>
<style>body{font:16px system-ui;max-width:560px;margin:10vh auto;padding:0 20px;color-scheme:light dark}
form{display:flex;gap:8px}input{flex:1}input,button{font:inherit;padding:8px 12px}img{width:100%;margin-top:20px;border-radius:12px}</style>
<h1>Describe an image</h1>
<form><input name="prompt" value="A heron reading a book" required maxlength="500"><button>Generate</button></form>
<p role="status"></p>
<script>
const form = document.querySelector("form"), status = document.querySelector("p");
form.onsubmit = async (event) => {
  event.preventDefault();
  form.querySelector("button").disabled = true;
  status.textContent = "Generating…";
  const response = await fetch("/generate", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ prompt: form.prompt.value }),
  });
  const { url, error } = await response.json();
  status.textContent = error ?? "";
  if (url) status.replaceChildren(Object.assign(new Image(), { src: url, alt: form.prompt.value }));
  form.querySelector("button").disabled = false;
};
</script>`;

async function generate(prompt) {
  const response = await fetch("https://fal.run/fal-ai/flux/schnell", {
    method: "POST",
    headers: { Authorization: `Key ${process.env.FAL_KEY}`, "Content-Type": "application/json" },
    body: JSON.stringify({ prompt, num_images: 1 }),
  });
  if (!response.ok) throw new Error(`fal answered ${response.status}: ${(await response.text()).slice(0, 300)}`);
  return (await response.json()).images[0].url;
}

const server = http.createServer(async (request, response) => {
  if (request.method === "GET" && request.url === "/") {
    return response.setHeader("Content-Type", "text/html").end(page);
  }
  // Only JSON, so that another website cannot spend the credit with a form.
  if (request.url !== "/generate" || request.headers["content-type"] !== "application/json") {
    return response.writeHead(404).end();
  }
  let result;
  try {
    let body = "";
    for await (const chunk of request) body += chunk;
    result = { url: await generate(JSON.parse(body).prompt) };
  } catch (error) {
    result = { error: error.message };
  }
  response.setHeader("Content-Type", "application/json").end(JSON.stringify(result));
});

const port = process.env.PORT ?? 3000;
server.listen(port, "127.0.0.1", () => console.log(`http://localhost:${port}`));
