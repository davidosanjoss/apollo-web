import { message } from "../message.js";

const status = document.querySelector(".painel > .status:first-child");
status.textContent += " e módulo carregados";
status.className += " pronto";

document.querySelector("button").addEventListener("click", () => {
    status.textContent = message;
    status.className = "status concluido";
});
