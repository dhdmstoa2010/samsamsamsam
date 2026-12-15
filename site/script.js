const copyButtons = document.querySelectorAll("[data-copy]");
const copyStatus = document.querySelector(".copy-status");

for (const button of copyButtons) {
  const command = document.getElementById(button.dataset.copy);
  if (!command) continue;

  button.hidden = false;
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(command.textContent);
      copyStatus.textContent = "실행 명령을 복사했습니다.";
    } catch {
      const selection = window.getSelection();
      if (selection) {
        const range = document.createRange();
        range.selectNodeContents(command);
        selection.removeAllRanges();
        selection.addRange(range);
      }
      copyStatus.textContent = "선택된 명령을 복사해 주세요.";
    }
  });
}

const sidebarList = document.querySelector(".sidebar ul");
const sections = Array.from(sidebarList.querySelectorAll("a[href^='#']"), (link) => ({
  link,
  section: document.getElementById(link.hash.slice(1)),
})).filter(({ section }) => section);
const documentRoot = document.documentElement;
let currentLink = sidebarList.querySelector("[aria-current]");
let updatePending = false;

function updateCurrentSection() {
  updatePending = false;
  const scrollPadding = parseFloat(getComputedStyle(documentRoot).scrollPaddingTop) || 0;
  const readingLine = scrollPadding + 8;
  const scrollRange = documentRoot.scrollHeight - documentRoot.clientHeight;
  let activeLink = sections[0].link;

  if (scrollRange > 0 && window.scrollY >= scrollRange - 2) {
    // Near the bottom, several headings can share the same scroll position.
    const linkedSection = sections.find(({ link, section }) => {
      const top = section.getBoundingClientRect().top;
      return link.hash === window.location.hash && top >= scrollPadding - 2 && top < window.innerHeight;
    });
    activeLink = linkedSection?.link ?? sections.at(-1).link;
  } else {
    for (const { link, section } of sections) {
      if (section.getBoundingClientRect().top > readingLine) break;
      activeLink = link;
    }
  }

  if (activeLink === currentLink) return;
  currentLink?.removeAttribute("aria-current");
  activeLink.setAttribute("aria-current", "location");
  currentLink = activeLink;

  if (sidebarList.scrollWidth > sidebarList.clientWidth) {
    const item = activeLink.getBoundingClientRect();
    const visible = sidebarList.getBoundingClientRect();
    if (item.left < visible.left) sidebarList.scrollLeft += item.left - visible.left;
    if (item.right > visible.right) sidebarList.scrollLeft += item.right - visible.right;
  }
}

function scheduleSectionUpdate() {
  if (updatePending) return;
  updatePending = true;
  requestAnimationFrame(updateCurrentSection);
}

window.addEventListener("scroll", scheduleSectionUpdate, { passive: true });
window.addEventListener("resize", scheduleSectionUpdate);
window.addEventListener("hashchange", scheduleSectionUpdate);
window.addEventListener("load", scheduleSectionUpdate);
scheduleSectionUpdate();

if ("IntersectionObserver" in window) {
  const revealSections = new IntersectionObserver((entries, observer) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      entry.target.classList.add("section-entered");
      observer.unobserve(entry.target);
    }
  }, { rootMargin: "0px 0px -8% 0px" });

  for (const { section } of sections.slice(1)) {
    revealSections.observe(section);
  }
}
